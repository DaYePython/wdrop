//! Native macOS integration for the development application.
//!
//! Create and poll ClipboardMonitor on the main thread. Reset it on resume so copies
//! made during a pause are ignored. Prepare a paste before loading the selection,
//! write the formats, then finish after the Sheet gives up keyboard focus.

#[cfg(target_os = "macos")]
mod clipboard;
#[cfg(target_os = "macos")]
mod drag;
#[cfg(target_os = "macos")]
pub use drag::{CardDrag, DragResult};
#[cfg(target_os = "macos")]
mod paste;
#[cfg(target_os = "macos")]
mod status;
#[cfg(target_os = "macos")]
pub use clipboard::{
    ClipboardError, ClipboardMonitor, ClipboardSnapshot, write_clipboard, write_to_pasteboard,
};
#[cfg(all(target_os = "macos", feature = "native-smoke"))]
pub use paste::PasteFixture;
#[cfg(target_os = "macos")]
pub use paste::{PasteOutcome, PasteRequest, SheetDialog};
#[cfg(target_os = "macos")]
pub use status::{PromiseDelivery, ShortcutRuntime, StatusAction, StatusItem, StatusItemDropHost};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod management;
#[cfg(target_os = "macos")]
pub use management::{GuideOutcome, GuidedPermission, LoginItemStatus, SymbolWeight};
#[cfg(target_os = "macos")]
mod menu;
#[cfg(target_os = "macos")]
pub use menu::MenuEntry;

#[cfg(target_os = "macos")]
mod preferences;

#[cfg(target_os = "macos")]
pub use macos::{PlatformCapabilities, WindowPlacement};

#[cfg(not(target_os = "macos"))]
mod cross_platform;
#[cfg(not(target_os = "macos"))]
pub use cross_platform::*;

#[cfg(target_os = "macos")]
pub type Pasteboard = objc2::rc::Retained<objc2_app_kit::NSPasteboard>;
