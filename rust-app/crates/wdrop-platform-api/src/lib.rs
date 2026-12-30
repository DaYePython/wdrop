pub mod symbols;

use std::{path::PathBuf, time::Duration};
pub use wdrop_domain::Zone;
pub use wdrop_domain::{ClipboardSnapshot, Representation};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapabilitySupport {
    Native,
    Fallback,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum OcrEngine {
    #[default]
    System,
    PpOcrV6,
}

impl OcrEngine {
    pub fn preference_value(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::PpOcrV6 => "ppOcrV6",
        }
    }

    pub fn from_preference(value: &str) -> Self {
        match value {
            "ppOcrV6" => Self::PpOcrV6,
            _ => Self::System,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct OcrResult {
    pub text: String,
    pub words: Vec<ImageTextWord>,
}

#[cfg(test)]
mod ocr_tests {
    use super::OcrEngine;

    #[test]
    fn system_ocr_is_the_default_engine() {
        assert_eq!(OcrEngine::default(), OcrEngine::System);
        assert_eq!(OcrEngine::from_preference(""), OcrEngine::System);
        assert_eq!(OcrEngine::from_preference("unknown"), OcrEngine::System);
    }

    #[test]
    fn ppocr_engine_preference_round_trips() {
        assert_eq!(
            OcrEngine::from_preference(OcrEngine::PpOcrV6.preference_value()),
            OcrEngine::PpOcrV6
        );
    }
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
    pub reduced_motion: CapabilitySupport,
}

/// Local capture and external processing permissions read from clipboard opt-out markers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipboardCapturePolicy {
    pub include_history: bool,
    pub allow_external_processing: bool,
}

impl ClipboardCapturePolicy {
    /// An absent marker or nonzero marker permits its corresponding operation.
    pub const fn from_opt_out_markers(
        include_history: Option<u32>,
        external_upload: Option<u32>,
    ) -> Self {
        Self {
            include_history: !matches!(include_history, Some(0)),
            allow_external_processing: !matches!(external_upload, Some(0)),
        }
    }
}

pub type DropCollection = ([u8; 16], String, String);

/// A word in reading order on the current preview. Coordinates are fractions of
/// the decoded image, measured from its top left, independent of viewport zoom.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct ImageTextWord {
    pub text: String,
    pub line: usize,
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropTarget {
    Shelf,
    Library,
    Collection([u8; 16]),
}

pub struct DropLayout {
    pub width: f32,
    pub height: f32,
    pub library_height: f32,
    pub collection_width: f32,
}

impl DropLayout {
    pub const LEFT: f32 = 28.;
    pub const TOP: f32 = 72.;
    pub const BOTTOM: f32 = 62.;
    pub const GAP: f32 = 14.;
    pub const COLLECTION_GAP: f32 = 8.;
    pub const COLLECTION_HEIGHT: f32 = 30.;

    pub fn new(width: f32, height: f32, count: usize) -> Self {
        let width = ((width - 2. * Self::LEFT - Self::GAP) / 2.).max(0.);
        let height = (height - Self::TOP - Self::BOTTOM).max(0.);
        let library_height = if count == 0 {
            height
        } else {
            (height - Self::COLLECTION_GAP - Self::COLLECTION_HEIGHT).max(0.)
        };
        let stride = (width + Self::COLLECTION_GAP) / count.max(1) as f32;
        Self {
            width,
            height,
            library_height,
            collection_width: (stride - Self::COLLECTION_GAP).clamp(0., 180.),
        }
    }

    pub fn target_at(
        &self,
        left: f32,
        top: f32,
        collections: &[DropCollection],
    ) -> Option<DropTarget> {
        let vertical = top - Self::TOP;
        if !(0. ..self.height).contains(&vertical) {
            return None;
        }
        let horizontal = left - Self::LEFT;
        if (0. ..self.width).contains(&horizontal) {
            return Some(DropTarget::Shelf);
        }
        let right = horizontal - self.width - Self::GAP;
        if !(0. ..self.width).contains(&right) {
            return None;
        }
        if vertical < self.library_height {
            return Some(DropTarget::Library);
        }
        if vertical < self.library_height + Self::COLLECTION_GAP {
            return None;
        }
        let stride = self.collection_width + Self::COLLECTION_GAP;
        let start = (self.width + Self::COLLECTION_GAP - stride * collections.len() as f32) / 2.;
        collections
            .iter()
            .enumerate()
            .find_map(|(index, (id, _, _))| {
                let offset = right - start - index as f32 * stride;
                (0. ..self.collection_width)
                    .contains(&offset)
                    .then_some(DropTarget::Collection(*id))
            })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DropSelection {
    pub target: Option<DropTarget>,
    pub storage: Option<wdrop_domain::StorageMode>,
    pub shortcut: Option<wdrop_domain::StorageMode>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropEvent {
    Entered {
        hover: Hover,
        collections: Vec<DropCollection>,
        selection: DropSelection,
    },
    Updated(DropSelection),
    Exited,
    Dropped,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendToRequest {
    pub zone: Zone,
    pub paths: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusAction {
    ToggleSheet,
    OpenSheet,
    OpenShelf,
    OpenLibrary,
    OpenManagement,
    OpenSettings,
    CheckForUpdates,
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

#[cfg(test)]
mod tests {
    use super::ClipboardCapturePolicy;

    #[test]
    fn clipboard_history_and_external_processing_opt_outs_are_independent() {
        assert_eq!(
            ClipboardCapturePolicy::from_opt_out_markers(Some(0), Some(1)),
            ClipboardCapturePolicy {
                include_history: false,
                allow_external_processing: true,
            }
        );
        assert_eq!(
            ClipboardCapturePolicy::from_opt_out_markers(Some(1), Some(0)),
            ClipboardCapturePolicy {
                include_history: true,
                allow_external_processing: false,
            }
        );
        assert_eq!(
            ClipboardCapturePolicy::from_opt_out_markers(None, None),
            ClipboardCapturePolicy {
                include_history: true,
                allow_external_processing: true,
            }
        );
    }
}
