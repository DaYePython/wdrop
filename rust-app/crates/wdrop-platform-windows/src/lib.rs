#![cfg(windows)]

mod agent;
mod clipboard;
mod icons;
mod instance;
mod login;
mod menu;
mod recognition;
mod thumbnail;
pub use recognition::TextRecognizer;
mod tray;
mod window;

pub use agent::WindowsAgentAuthorizer;
pub use clipboard::{ClipboardReader, write_clipboard_media};

pub fn agent_authorizer()
-> std::sync::Arc<dyn wdrop_agent_ipc::PeerAuthorizer<wdrop_agent::PeerIdentity>> {
    std::sync::Arc::new(WindowsAgentAuthorizer::default())
}
pub use icons::{source_application_icon, source_application_name};
pub use instance::acquire_instance;
pub use login::{login_item_status, open_login_items_settings, set_login_item_enabled};
pub use menu::{menu_anchor, popup, popup_above};
pub use thumbnail::image_thumbnail;
pub use tray::Tray;
use wdrop_platform_api::{ClipboardError, ClipboardSnapshot, MenuEntry, StatusAction};
pub use window::{hide_sheet, present_manager, present_startup_notice, show_sheet};

pub const CAPABILITIES: wdrop_platform_api::Capabilities = {
    use wdrop_platform_api::CapabilitySupport::*;
    wdrop_platform_api::Capabilities {
        tray: Native,
        global_shortcuts: Native,
        login_item: Native,
        clipboard: Native,
        automatic_paste: Fallback,
        quick_preview: Fallback,
        drag_drop: Unsupported,
        permission_guide: Unsupported,
        updates: Unsupported,
        agent_access: Native,
        native_dialogs: Unsupported,
        text_recognition: Native,
    }
};

#[derive(Clone, Copy, Debug, Default)]
pub struct MenuAnchor {
    pub(crate) owner: usize,
    pub(crate) x: i32,
    pub(crate) y: i32,
}

pub fn install_application_icon() {
    let _ = icons::application_icon();
}
