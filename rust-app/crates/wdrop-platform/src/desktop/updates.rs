use super::{Path, Platform, StatusItem};
#[cfg(windows)]
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
};

#[cfg(windows)]
static UPDATE_AVAILABLE: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static UPDATE_CHECKS: OnceLock<async_channel::Sender<()>> = OnceLock::new();
#[cfg(windows)]
static AGENT: OnceLock<AgentHandler> = OnceLock::new();

#[cfg(windows)]
struct AgentHandler {
    prepare: Box<dyn Fn() -> Result<(), String> + Send + Sync>,
    resume: Box<dyn Fn() + Send + Sync>,
}

#[cfg(windows)]
pub struct UpdateAgentGuard(Option<&'static AgentHandler>);

#[cfg(windows)]
impl Drop for UpdateAgentGuard {
    fn drop(&mut self) {
        if let Some(agent) = self.0 {
            (agent.resume)();
        }
    }
}

pub struct VerifiedUpdateFlow;

impl VerifiedUpdateFlow {
    pub fn has_feed(&self) -> bool {
        false
    }
    pub fn started(&self) -> bool {
        false
    }
    pub fn can_check(&self) -> bool {
        false
    }
    pub fn automatic(&self) -> bool {
        false
    }
    pub fn set_automatic(&self, _enabled: bool) -> Result<(), &'static str> {
        Err("当前平台不支持自动更新")
    }
    pub fn check(&self) -> Result<(), &'static str> {
        Err("updates are not available on this platform yet")
    }
}

impl Platform {
    pub fn set_update_agent_handler(
        prepare: impl Fn() -> Result<(), String> + Send + Sync + 'static,
        resume: impl Fn() + Send + Sync + 'static,
    ) {
        #[cfg(windows)]
        AGENT.get_or_init(|| AgentHandler {
            prepare: Box::new(prepare),
            resume: Box::new(resume),
        });
        #[cfg(not(windows))]
        drop((prepare, resume));
    }

    #[cfg(windows)]
    pub fn suspend_agent_for_update() -> Result<UpdateAgentGuard, String> {
        let guard = UpdateAgentGuard(AGENT.get());
        if let Some(agent) = guard.0 {
            (agent.prepare)()?;
        }
        Ok(guard)
    }

    pub fn start_updates(
        _database: &Path,
        writable: bool,
        status: Option<&StatusItem>,
    ) -> Option<async_channel::Receiver<()>> {
        #[cfg(windows)]
        if writable {
            let (sender, receiver) = async_channel::unbounded();
            if UPDATE_CHECKS.set(sender).is_err() {
                return None;
            }
            if let Some(status) = status {
                status.set_update_handler(Self::update_available, Self::check_for_updates);
            }
            return Some(receiver);
        }
        #[cfg(not(windows))]
        let _ = (writable, status);
        None
    }

    pub fn updates() -> VerifiedUpdateFlow {
        VerifiedUpdateFlow
    }

    pub fn update_available() -> bool {
        #[cfg(windows)]
        return UPDATE_AVAILABLE.load(Ordering::Relaxed);
        #[cfg(not(windows))]
        false
    }

    pub fn check_for_updates() -> bool {
        #[cfg(windows)]
        return UPDATE_CHECKS
            .get()
            .is_some_and(|sender| sender.try_send(()).is_ok());
        #[cfg(not(windows))]
        false
    }

    #[cfg(windows)]
    pub fn set_update_available(available: bool) {
        UPDATE_AVAILABLE.store(available, Ordering::Relaxed);
    }
}
