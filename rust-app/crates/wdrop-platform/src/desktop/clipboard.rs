use crate::{
    ClipboardError, ClipboardSnapshot, PasteOutcome, Representation, backend::ClipboardReader,
};
use arboard::Clipboard;
use std::time::Duration;
use wdrop_domain::RegisteredPreferenceDefaults;

pub type Pasteboard = ();

pub struct ClipboardMonitor {
    clipboard: ClipboardReader,
    policy: RegisteredPreferenceDefaults,
}

impl ClipboardMonitor {
    pub fn new() -> Result<Self, ClipboardError> {
        Ok(Self {
            clipboard: ClipboardReader::new()?,
            policy: RegisteredPreferenceDefaults::default(),
        })
    }

    pub fn on_pasteboard(_pasteboard: Pasteboard) -> Result<Self, ClipboardError> {
        Self::new()
    }

    pub fn with_preferences(mut self, prefs: &RegisteredPreferenceDefaults) -> Self {
        self.apply_preferences(prefs);
        self
    }

    pub fn apply_preferences(&mut self, prefs: &RegisteredPreferenceDefaults) {
        self.policy = prefs.clone();
    }

    pub fn interval(&self) -> Duration {
        Duration::from_millis(500)
    }

    pub fn reset(&mut self) {
        self.clipboard.reset();
    }

    pub fn poll(&mut self) -> Option<ClipboardSnapshot> {
        if !self.policy.records_clipboard {
            return None;
        }
        self.clipboard.poll(&self.policy)
    }
}

pub fn write_clipboard(formats: &[Representation]) -> Result<(), ClipboardError> {
    let text = formats
        .iter()
        .find(|format| {
            format.type_id.contains("plain-text") || format.type_id == "public.utf8-plain-text"
        })
        .and_then(|format| String::from_utf8(format.data.clone()).ok());
    let Some(text) = text else {
        #[cfg(windows)]
        return crate::backend::write_clipboard_media(formats);
        #[cfg(target_os = "linux")]
        return Err(ClipboardError::ItemCreation);
    };
    #[cfg(windows)]
    if formats
        .iter()
        .any(|format| matches!(format.type_id.as_str(), "public.html" | "public.rtf"))
    {
        return crate::backend::write_clipboard_rich(formats);
    }
    let mut clipboard =
        Clipboard::new().map_err(|error| ClipboardError::Unavailable(error.to_string()))?;
    clipboard
        .set_text(text)
        .map_err(|error| ClipboardError::Unavailable(error.to_string()))?;
    #[cfg(windows)]
    crate::backend::mark_clipboard_written();
    Ok(())
}

pub fn write_to_pasteboard(
    _board: &Pasteboard,
    formats: &[Representation],
) -> Result<(), ClipboardError> {
    write_clipboard(formats)
}

pub struct PasteRequest {
    #[cfg(windows)]
    target: Option<isize>,
}

impl PasteRequest {
    pub fn prepare(_private_board: Option<Pasteboard>) -> Self {
        #[cfg(windows)]
        {
            Self {
                target: crate::backend::previous_foreground(),
            }
        }
        #[cfg(not(windows))]
        {
            Self {}
        }
    }

    pub fn write(self, formats: &[Representation]) -> Result<Self, String> {
        write_clipboard(formats).map_err(|error| error.to_string())?;
        Ok(self)
    }

    pub fn write_copy(self, formats: &[Representation]) -> Result<Self, String> {
        write_clipboard(formats).map_err(|error| error.to_string())?;
        Ok(self)
    }

    pub fn finish(self) -> PasteOutcome {
        #[cfg(windows)]
        if let Some(target) = self.target
            && crate::backend::send_paste(target)
        {
            return PasteOutcome::Pasted;
        }
        PasteOutcome::CopyOnly
    }

    pub async fn finish_sheet(
        self,
        _title: &str,
        _message: &str,
        _confirm: &str,
        _cancel: &str,
    ) -> PasteOutcome {
        #[cfg(windows)]
        if let Some(target) = self.target
            && crate::backend::send_paste(target)
        {
            return PasteOutcome::Pasted;
        }
        PasteOutcome::CopyOnly
    }
}
