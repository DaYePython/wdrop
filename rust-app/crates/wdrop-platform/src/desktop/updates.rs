use super::{Path, Platform, StatusItem};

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
        _prepare: impl Fn() -> Result<(), String> + Send + Sync + 'static,
        _resume: impl Fn() + Send + Sync + 'static,
    ) {
    }

    pub fn start_updates(
        _database: &Path,
        _writable: bool,
        _status: Option<&StatusItem>,
    ) -> Option<async_channel::Receiver<()>> {
        None
    }

    pub fn updates() -> VerifiedUpdateFlow {
        VerifiedUpdateFlow
    }

    pub fn update_available() -> bool {
        false
    }

    pub fn check_for_updates() -> bool {
        false
    }
}
