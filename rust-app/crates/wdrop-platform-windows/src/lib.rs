#![cfg(windows)]

mod clipboard;
mod icons;
mod login;
mod menu;
mod tray;
mod window;

pub use clipboard::ClipboardReader;
pub use icons::source_application_icon;
pub use login::{login_item_status, open_login_items_settings, set_login_item_enabled};
pub use menu::{menu_anchor, popup, popup_above};
pub use tray::Tray;
use wdrop_platform_api::{ClipboardError, ClipboardSnapshot, MenuEntry, StatusAction};
pub use window::{hide_sheet, present_manager, show_sheet};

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
        agent_access: Unsupported,
        native_dialogs: Unsupported,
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
