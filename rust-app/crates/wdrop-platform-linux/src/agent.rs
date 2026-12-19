use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use wdrop_agent::{
    IdentityStrength, PeerIdentity, is_shared_runtime_name, normalize_interpreter_name,
    resolve_script_identity,
};
use wdrop_agent_ipc::{LocalConnection, PeerAuthorizer};

pub struct UnixAgentAuthorizer {
    system: Mutex<System>,
}

impl Default for UnixAgentAuthorizer {
    fn default() -> Self {
        Self {
            system: Mutex::new(System::new()),
        }
    }
}

impl PeerAuthorizer<PeerIdentity> for UnixAgentAuthorizer {
    fn authorize(&self, connection: &LocalConnection) -> Option<PeerIdentity> {
        let uid = connection.peer_uid()?;
        if uid != unsafe { libc::geteuid() } {
            return None;
        }
        let helper_pid = sysinfo::Pid::from_u32(connection.client_pid()?);
        let expected = wdrop_agent::helper_path()?;
        let mut system = self.system.lock().unwrap();
        let executable = ProcessRefreshKind::nothing().with_exe(UpdateKind::Always);
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[helper_pid]),
            true,
            executable,
        );
        let helper_proc = system.process(helper_pid)?;
        let helper_path = helper_proc.exe()?;
        if canonical(helper_path) != canonical(&expected) {
            return None;
        }
        let helper_start = helper_proc.start_time();
        if helper_start == 0 {
            return None;
        }
        let mut child_start = helper_start;
        let mut parent = helper_proc.parent();
        let mut chain = vec![(helper_pid, helper_start, parent, helper_path.to_owned())];
        for _ in 0..8 {
            let pid = parent?;
            system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, executable);
            let process = system.process(pid)?;
            if pid.as_u32() <= 1 || process.start_time() == 0 || process.start_time() > child_start
            {
                return None;
            }
            child_start = process.start_time();
            let path = process.exe()?.to_path_buf();
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            chain.push((pid, child_start, process.parent(), path.clone()));
            if matches!(
                path.to_str()?,
                "/bin/bash"
                    | "/bin/sh"
                    | "/bin/zsh"
                    | "/usr/bin/arch"
                    | "/usr/bin/env"
                    | "/usr/bin/timeout"
                    | "/usr/bin/bash"
                    | "/usr/bin/sh"
                    | "/usr/bin/zsh"
                    | "/bin/dash"
                    | "/usr/bin/dash"
            ) {
                parent = process.parent();
                continue;
            }
            let verified = || {
                let mut snapshot = System::new();
                let pids: Vec<_> = chain.iter().map(|entry| entry.0).collect();
                snapshot.refresh_processes_specifics(
                    ProcessesToUpdate::Some(&pids),
                    true,
                    executable,
                );
                chain.iter().all(|(pid, start, parent, path)| {
                    snapshot.process(*pid).is_some_and(|process| {
                        process.start_time() == *start
                            && process.parent() == *parent
                            && process.exe() == Some(path.as_path())
                    })
                })
            };
            if is_shared_runtime_name(name) {
                let interpreter = normalize_interpreter_name(name);
                let details = executable
                    .with_cmd(UpdateKind::Always)
                    .with_environ(UpdateKind::Always)
                    .with_cwd(UpdateKind::Always);
                system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, details);
                let process = system.process(pid)?;
                let argv: Vec<String> = process
                    .cmd()
                    .iter()
                    .map(|s| s.to_string_lossy().into_owned())
                    .collect();
                let env_pairs: Vec<(String, String)> = process
                    .environ()
                    .iter()
                    .filter_map(|e| {
                        let text = e.to_string_lossy();
                        let (k, v) = text.split_once('=')?;
                        Some((k.to_owned(), v.to_owned()))
                    })
                    .collect();
                let script =
                    resolve_script_identity(&interpreter, &argv, &env_pairs, process.cwd());
                return verified().then(|| {
                    PeerIdentity::for_runtime(
                        &path,
                        interpreter,
                        script,
                        helper_pid.as_u32(),
                        helper_start,
                    )
                });
            }
            if !verified() {
                return None;
            }
            return Some(PeerIdentity {
                key: format!("path:{}", path.to_string_lossy()),
                strength: IdentityStrength::UnverifiedPath,
                signing_identifier: None,
                package_identity: None,
                executable_path: path.to_string_lossy().into_owned(),
                script_path: None,
                session: None,
            });
        }
        None
    }
}

pub fn agent_authorizer() -> Arc<dyn PeerAuthorizer<PeerIdentity>> {
    Arc::new(UnixAgentAuthorizer::default())
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}
