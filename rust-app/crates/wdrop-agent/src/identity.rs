use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU8, Ordering},
};
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};
use unicode_segmentation::UnicodeSegmentation;
use wdrop_agent_protocol::PeerKey;
use wdrop_domain::{AgentClientRecord, AgentDecision};

pub fn helper_path() -> Option<std::path::PathBuf> {
    let helper = match std::env::var_os("WDROP_MCP_HELPER_PATH") {
        Some(path) => std::path::PathBuf::from(path),
        None => std::env::current_exe()
            .ok()?
            .with_file_name(format!("wdrop-mcp{}", std::env::consts::EXE_SUFFIX)),
    };
    let metadata = helper.metadata().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return None;
        }
    }
    metadata.is_file().then_some(helper)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IdentityStrength {
    VerifiedSignature,
    VerifiedPackage,
    VerifiedScript,
    UnverifiedPath,
    SessionOnly,
}

#[derive(Debug)]
pub struct SessionApproval {
    pub id: String,
    pub interpreter: String,
    pub process_id: i32,
    decision: AtomicU8,
    display_name: Mutex<Option<String>>,
}

impl SessionApproval {
    pub fn new(id: String, interpreter: String, process_id: i32) -> Self {
        Self {
            id,
            interpreter,
            process_id,
            decision: AtomicU8::new(0),
            display_name: Mutex::new(None),
        }
    }

    pub fn decision(&self) -> Option<AgentDecision> {
        match self.decision.load(Ordering::SeqCst) {
            1 => Some(AgentDecision::Allowed),
            2 => Some(AgentDecision::Denied),
            _ => None,
        }
    }

    pub fn decide(&self, decision: AgentDecision) {
        match decision {
            AgentDecision::Allowed => {
                let _ = self
                    .decision
                    .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst);
            }
            AgentDecision::Denied => self.decision.store(2, Ordering::SeqCst),
        }
    }

    pub fn granted_name(&self) -> Option<String> {
        (self.decision() == Some(AgentDecision::Allowed))
            .then(|| self.display_name.lock().unwrap().clone())
            .flatten()
            .or_else(|| {
                (self.decision() == Some(AgentDecision::Allowed)).then(|| self.interpreter.clone())
            })
    }

    pub fn set_display_name(&self, name: String) {
        self.display_name.lock().unwrap().get_or_insert(name);
    }
}

#[derive(Clone, Debug)]
pub struct PeerIdentity {
    pub key: String,
    pub strength: IdentityStrength,
    pub signing_identifier: Option<String>,
    pub package_identity: Option<String>,
    pub executable_path: String,
    pub script_path: Option<String>,
    pub session: Option<Arc<SessionApproval>>,
}

impl PeerIdentity {
    pub fn for_runtime(
        executable: &std::path::Path,
        interpreter: String,
        script: Option<std::path::PathBuf>,
        helper_pid: u32,
        helper_start: u64,
    ) -> Self {
        let script_path = script.and_then(|path| path.into_os_string().into_string().ok());
        let (key, strength, session) = if let Some(path) = &script_path {
            (
                format!("script:{interpreter}:{path}"),
                IdentityStrength::VerifiedScript,
                None,
            )
        } else {
            let key = format!("helper:{helper_pid}:{helper_start}");
            let session = SessionApproval::new(key.clone(), interpreter, helper_pid as i32);
            (key, IdentityStrength::SessionOnly, Some(Arc::new(session)))
        };
        Self {
            key,
            strength,
            signing_identifier: None,
            package_identity: None,
            executable_path: executable.to_string_lossy().into_owned(),
            script_path,
            session,
        }
    }

    pub fn client_record(
        &self,
        reported_name: Option<&str>,
        reported_title: Option<&str>,
        now: f64,
    ) -> AgentClientRecord {
        let reported = reported_title.or(reported_name).unwrap_or_default();
        let filtered: String = reported
            .chars()
            .filter(|character| {
                !matches!(
                    character.general_category(),
                    GeneralCategory::Control | GeneralCategory::Format
                )
            })
            .collect();
        let filtered = filtered.trim();
        let fallback_target = self.script_path.as_deref().unwrap_or(&self.executable_path);
        let display_name = if filtered.is_empty() {
            std::path::Path::new(fallback_target)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("Agent")
                .to_owned()
        } else {
            filtered.graphemes(true).take(80).collect()
        };
        let verified_id = self
            .signing_identifier
            .clone()
            .or_else(|| self.package_identity.clone());
        let displayed_path = verified_id.is_none().then(|| {
            self.script_path
                .clone()
                .unwrap_or_else(|| self.executable_path.clone())
        });
        AgentClientRecord {
            client_key: self.key.clone(),
            display_name,
            signing_identifier: verified_id,
            executable_path: displayed_path,
            decision: None,
            access: None,
            first_seen_at: now,
            last_call_at: now,
        }
    }
}

impl PeerKey for PeerIdentity {
    fn agent_key(&self) -> String {
        self.key.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn ambiguous_runtime_grant_ends_with_helper_generation_or_revocation() {
        let runtime = |started| {
            PeerIdentity::for_runtime(Path::new("node"), "node".into(), None, 42, started)
        };
        let peer = runtime(100);
        assert_ne!(peer.key, runtime(101).key);
        let session = peer.session.unwrap();
        session.set_display_name("本地客户端".into());
        session.decide(AgentDecision::Allowed);
        assert_eq!(session.granted_name().as_deref(), Some("本地客户端"));
        session.decide(AgentDecision::Denied);
        session.decide(AgentDecision::Allowed);
        assert_eq!(session.decision(), Some(AgentDecision::Denied));
        assert_eq!(session.granted_name(), None);
    }

    #[test]
    fn script_approval_displays_the_script_and_filters_reported_title() {
        let peer = PeerIdentity::for_runtime(
            Path::new("node"),
            "node".into(),
            Some("agent.js".into()),
            42,
            100,
        );
        assert!(peer.session.is_none());
        let record = peer.client_record(None, Some(" 测试\u{202e}\n "), 1.);
        assert_eq!(record.client_key, "script:node:agent.js");
        assert_eq!(record.display_name, "测试");
        let title = format!("\u{00ad}\u{061c}{}🇨🇳尾", "好".repeat(79));
        let record = peer.client_record(Some(&title), None, 1.);
        assert_eq!(record.display_name, format!("{}🇨🇳", "好".repeat(79)));
        assert_eq!(record.executable_path.as_deref(), Some("agent.js"));
        assert!(record.signing_identifier.is_none());
    }
}
