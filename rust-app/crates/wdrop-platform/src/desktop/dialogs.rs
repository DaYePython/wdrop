use super::Platform;
use crate::GuideOutcome;
#[cfg(not(windows))]
use crate::LargeFileChoice;
use gpui::BackgroundExecutor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuidedPermission {
    Accessibility,
    FullDiskAccess,
}

impl GuidedPermission {
    pub const DISK_DESCRIPTION: &'static str =
        "Optional. Preview and manage protected files from other apps.";

    pub fn uses_app_picker() -> bool {
        true
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Accessibility => "Automatic Paste",
            Self::FullDiskAccess => "Full Disk Access",
        }
    }

    pub fn open_settings(self) -> bool {
        false
    }
}

pub struct SheetDialog;

impl SheetDialog {
    pub async fn confirm(_title: &str, _message: &str, _confirm: &str, _cancel: &str) -> bool {
        false
    }

    pub async fn edit(
        _title: &str,
        _confirm: &str,
        _cancel: &str,
        _placeholder: &str,
        _name: &str,
        _text: Option<&str>,
        _warning: Option<&str>,
    ) -> Option<(String, Option<String>)> {
        None
    }
}

impl Platform {
    pub async fn confirm_file_copy(
        _title: String,
        _message: String,
        _copy: String,
        _keep: String,
        _cancel: String,
    ) -> Option<bool> {
        None
    }

    pub async fn edit_text(_title: String, _initial: String, _chinese: bool) -> Option<String> {
        None
    }

    pub async fn prompt_text(
        _title: &str,
        _initial: &str,
        _secure: bool,
        _chinese: bool,
    ) -> Option<String> {
        None
    }

    pub async fn choose_apps(_chinese: bool) -> Vec<String> {
        Vec::new()
    }

    pub fn accessibility_is_trusted() -> bool {
        false
    }

    pub async fn permission_guide(
        _permission: GuidedPermission,
        _labels: [String; 4],
        _executor: BackgroundExecutor,
    ) -> GuideOutcome {
        GuideOutcome::Cancelled
    }
}

#[cfg(windows)]
pub use crate::backend::large_file_choice;

#[cfg(not(windows))]
pub fn large_file_choice(_chinese: bool, _bytes: i64) -> LargeFileChoice {
    LargeFileChoice::Cancel
}

#[cfg(windows)]
pub fn confirm_cut(chinese: bool) -> bool {
    use wdrop_domain::PreferenceKey;
    if Platform::preference_bool(PreferenceKey::HAS_EXPLAINED_CUT, false) {
        return true;
    }
    let confirmed = crate::backend::confirm_cut(chinese);
    if confirmed {
        Platform::set_preference_bool(PreferenceKey::HAS_EXPLAINED_CUT, true);
    }
    confirmed
}

#[cfg(not(windows))]
pub fn confirm_cut(_chinese: bool) -> bool {
    false
}
