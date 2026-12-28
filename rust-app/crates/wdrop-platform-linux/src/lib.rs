#![cfg(target_os = "linux")]

use arboard::Clipboard;
mod agent;
mod recognition;
pub use agent::{UnixAgentAuthorizer, agent_authorizer};
pub use recognition::TextRecognizer;
use wdrop_domain::RegisteredPreferenceDefaults;
use wdrop_platform_api::{ClipboardError, ClipboardSnapshot, LoginItemStatus, Representation};

pub const CAPABILITIES: wdrop_platform_api::Capabilities = {
    use wdrop_platform_api::CapabilitySupport::*;
    wdrop_platform_api::Capabilities {
        tray: Unsupported,
        global_shortcuts: Unsupported,
        login_item: Unsupported,
        clipboard: Fallback,
        automatic_paste: Fallback,
        quick_preview: Fallback,
        drag_drop: Unsupported,
        permission_guide: Unsupported,
        updates: Unsupported,
        agent_access: Fallback,
        native_dialogs: Unsupported,
        text_recognition: Fallback,
        reduced_motion: Fallback,
    }
};

pub fn prefers_reduced_motion() -> bool {
    true
}

pub struct ClipboardReader {
    clipboard: Clipboard,
    last_text: Option<String>,
}

impl ClipboardReader {
    pub fn new() -> Result<Self, ClipboardError> {
        let mut clipboard =
            Clipboard::new().map_err(|error| ClipboardError::Unavailable(error.to_string()))?;
        let last_text = clipboard.get_text().ok();
        Ok(Self {
            clipboard,
            last_text,
        })
    }

    pub fn reset(&mut self) {
        self.last_text = self.clipboard.get_text().ok();
    }

    pub fn poll(&mut self, _policy: &RegisteredPreferenceDefaults) -> Option<ClipboardSnapshot> {
        let text = self.clipboard.get_text().ok()?;
        if text.is_empty() || self.last_text.as_deref() == Some(&text) {
            return None;
        }
        self.last_text = Some(text.clone());
        Some(ClipboardSnapshot {
            formats: vec![Representation::plain_text(&text)],
            file_paths: Vec::new(),
            source_app: None,
            source_app_name: None,
            allow_external_processing: true,
        })
    }
}

pub fn login_item_status() -> LoginItemStatus {
    LoginItemStatus::Unavailable
}

pub fn set_login_item_enabled(_enabled: bool) -> Result<(), String> {
    Err("当前平台不支持登录启动".into())
}

pub fn open_login_items_settings() {}
