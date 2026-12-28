//! Native macOS integration for the development application.
//!
//! Create and poll ClipboardMonitor on the main thread. Reset it on resume so copies
//! made during a pause are ignored. Prepare a paste before loading the selection,
//! write the formats, then finish after the Sheet gives up keyboard focus.

#![cfg(target_os = "macos")]

mod agent;
mod recognition;
pub use recognition::TextRecognizer;
mod clipboard;
mod drag;
mod integration;
mod macos;
mod management;
mod menu;
mod paste;
mod preferences;
mod status;
mod symbol_assets;
pub use integration::{PromptFocus, confirm_cut, copy_item, large_file_choice};

pub use agent::{MacAgentAuthorizer, agent_authorizer};
pub use clipboard::{ClipboardMonitor, write_clipboard, write_to_pasteboard};
pub use drag::CardDrag;
pub use macos::{PlatformCapabilities, WindowPlacement};
pub use management::GuidedPermission;
pub use management::SparkleUpdateDriver;
pub use menu::MenuAnchor;
#[cfg(feature = "native-smoke")]
pub use paste::PasteFixture;
pub use paste::{PasteRequest, SheetDialog};
pub use status::{ShortcutRuntime, StatusItem, StatusItemDropHost};
pub use wdrop_platform_api::*;

pub type Pasteboard = objc2::rc::Retained<objc2_app_kit::NSPasteboard>;

pub const CAPABILITIES: wdrop_platform_api::Capabilities = {
    use wdrop_platform_api::CapabilitySupport::*;
    wdrop_platform_api::Capabilities {
        tray: Native,
        global_shortcuts: Native,
        login_item: Native,
        clipboard: Native,
        automatic_paste: Native,
        quick_preview: Native,
        drag_drop: Native,
        permission_guide: Native,
        updates: Native,
        agent_access: Native,
        native_dialogs: Native,
        text_recognition: Native,
        reduced_motion: Native,
    }
};
