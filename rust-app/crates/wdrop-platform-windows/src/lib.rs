#![cfg(windows)]

mod agent;
mod clipboard;
mod dialogs;
mod drop;
mod icons;
mod instance;
mod login;
mod menu;
mod paste;
mod recognition;
mod thumbnail;
pub use recognition::TextRecognizer;
mod shake;
mod tray;
mod window;

pub use agent::WindowsAgentAuthorizer;
pub use clipboard::{
    ClipboardReader, mark_clipboard_written, write_clipboard_media, write_clipboard_rich,
};

pub fn drag_source() -> Option<(String, String)> {
    clipboard::drag_source()
}

pub fn agent_authorizer()
-> std::sync::Arc<dyn wdrop_agent_ipc::PeerAuthorizer<wdrop_agent::PeerIdentity>> {
    std::sync::Arc::new(WindowsAgentAuthorizer::default())
}
pub use dialogs::{
    choose_apps, confirm_dialog, confirm_file_copy, edit_dialog, edit_text, prompt_text,
};
pub use drop::{
    DropRegistration, DropUpdateHandler, DropUpdateSlot, ImportHandler, ImportHandlerSlot,
};
pub use drop::{begin_shake_drop, end_shake_drop, shake_drop_accepted};
pub use icons::{source_application_icon, source_application_name};
pub use instance::{acquire_instance, forward_send_to, install_send_to_entries};
pub use login::{login_item_status, open_login_items_settings, set_login_item_enabled};
pub use menu::{confirm_cut, large_file_choice, menu_anchor, popup, popup_above};
pub use paste::send_paste;
pub use thumbnail::image_thumbnail;
pub use tray::Tray;
use wdrop_platform_api::{ClipboardError, ClipboardSnapshot, MenuEntry, StatusAction};
pub use wdrop_platform_api::{DropEvent, Hover, IncomingDrop, SendToRequest, Zone};
pub use window::{
    begin_sheet_dismissal, finish_sheet_dismissal, hide_sheet, native_hwnd, prepare_sheet,
    present_manager, present_startup_notice, previous_foreground, restore_foreground, show_sheet,
};

pub const CAPABILITIES: wdrop_platform_api::Capabilities = {
    use wdrop_platform_api::CapabilitySupport::*;
    wdrop_platform_api::Capabilities {
        tray: Native,
        global_shortcuts: Native,
        login_item: Native,
        clipboard: Native,
        automatic_paste: Native,
        quick_preview: Fallback,
        drag_drop: Native,
        permission_guide: Unsupported,
        updates: Native,
        agent_access: Native,
        native_dialogs: Native,
        text_recognition: Native,
        reduced_motion: Native,
    }
};

pub fn prefers_reduced_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut enabled = 0i32;
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            std::ptr::addr_of_mut!(enabled).cast(),
            0,
        )
    };
    read == 0 || enabled == 0
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MenuAnchor {
    pub(crate) owner: usize,
    pub(crate) x: i32,
    pub(crate) y: i32,
}

pub fn install_application_icon() {
    let _ = icons::application_icon();
}
