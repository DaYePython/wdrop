use std::{path::PathBuf, time::Duration};
use wdrop_domain::Zone;
pub use wdrop_domain::{ClipboardSnapshot, Representation};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapabilitySupport {
    Native,
    Fallback,
    Unsupported,
}

impl CapabilitySupport {
    pub const fn available(self) -> bool {
        !matches!(self, Self::Unsupported)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub tray: CapabilitySupport,
    pub global_shortcuts: CapabilitySupport,
    pub login_item: CapabilitySupport,
    pub clipboard: CapabilitySupport,
    pub automatic_paste: CapabilitySupport,
    pub quick_preview: CapabilitySupport,
    pub drag_drop: CapabilitySupport,
    pub permission_guide: CapabilitySupport,
    pub updates: CapabilitySupport,
    pub agent_access: CapabilitySupport,
    pub native_dialogs: CapabilitySupport,
    pub text_recognition: CapabilitySupport,
}

pub type DropCollection = ([u8; 16], String, String);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LargeFileChoice {
    Copy,
    Reference,
    Cancel,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum SymbolWeight {
    Regular,
    Medium,
    Semibold,
    Bold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginItemStatus {
    Enabled,
    RequiresApproval,
    Disabled,
    Unavailable,
}

impl LoginItemStatus {
    pub fn is_registered(self) -> bool {
        matches!(self, Self::Enabled | Self::RequiresApproval)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuideOutcome {
    Granted,
    Finished,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromiseDelivery {
    pub paths: Vec<PathBuf>,
    pub incomplete: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hover {
    pub files: usize,
    pub promised: usize,
    pub image: bool,
    pub supported: bool,
    pub app: Option<String>,
    pub name: Option<String>,
}

pub struct IncomingDrop {
    pub copy: ClipboardSnapshot,
    pub zone: Zone,
    pub mode: wdrop_domain::StorageMode,
    pub collection: Option<[u8; 16]>,
    pub pending: Option<(
        async_channel::Receiver<PromiseDelivery>,
        std::sync::Arc<tempfile::TempDir>,
    )>,
    pub from_sheet: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusAction {
    ToggleSheet,
    OpenSheet,
    OpenShelf,
    OpenLibrary,
    OpenManagement,
    OpenSettings,
    Pause(Option<Duration>),
    Resume,
    RetrySaving,
    DisableAgentAccess,
    Quit,
}

pub enum MenuEntry<T> {
    Item(String, T, bool),
    Section(String),
    Submenu(String, Vec<Self>),
    Separator,
}

#[derive(Debug, thiserror::Error)]
pub enum ClipboardError {
    #[error("clipboard unavailable: {0}")]
    Unavailable(String),
    #[error("clipboard access requires the main thread")]
    NotMainThread,
    #[error("could not create a clipboard item")]
    ItemCreation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteOutcome {
    Pasted,
    CopyOnly,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragResult {
    Cancelled,
    Delivered,
    CommandMove,
}
