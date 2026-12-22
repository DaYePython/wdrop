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

#[cfg(windows)]
async fn on_dialog_thread<T: Send + 'static>(
    show: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (sender, receiver) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = sender.try_send(show());
    });
    receiver.recv().await.ok()
}

impl SheetDialog {
    pub async fn confirm(title: &str, message: &str, confirm: &str, cancel: &str) -> bool {
        #[cfg(windows)]
        {
            let (title, message, confirm, cancel) = (
                title.to_owned(),
                message.to_owned(),
                confirm.to_owned(),
                cancel.to_owned(),
            );
            return on_dialog_thread(move || {
                crate::backend::confirm_dialog(&title, &message, &confirm, &cancel)
            })
            .await
            .unwrap_or(false);
        }
        #[cfg(not(windows))]
        {
            let _ = (title, message, confirm, cancel);
            false
        }
    }

    pub async fn edit(
        title: &str,
        confirm: &str,
        cancel: &str,
        placeholder: &str,
        name: &str,
        text: Option<&str>,
        warning: Option<&str>,
    ) -> Option<(String, Option<String>)> {
        #[cfg(windows)]
        {
            let (title, confirm, cancel, placeholder, name, warning) = (
                title.to_owned(),
                confirm.to_owned(),
                cancel.to_owned(),
                placeholder.to_owned(),
                name.to_owned(),
                warning.map(str::to_owned),
            );
            let text = text.map(str::to_owned);
            return on_dialog_thread(move || {
                crate::backend::edit_dialog(
                    &title,
                    &confirm,
                    &cancel,
                    &placeholder,
                    &name,
                    text.as_deref(),
                    warning.as_deref(),
                )
            })
            .await
            .flatten();
        }
        #[cfg(not(windows))]
        {
            let _ = (title, confirm, cancel, placeholder, name, text, warning);
            None
        }
    }
}

impl Platform {
    pub async fn confirm_file_copy(
        title: String,
        message: String,
        copy: String,
        keep: String,
        cancel: String,
    ) -> Option<bool> {
        #[cfg(windows)]
        {
            return on_dialog_thread(move || {
                crate::backend::confirm_file_copy(&title, &message, &copy, &keep, &cancel)
            })
            .await
            .flatten();
        }
        #[cfg(not(windows))]
        {
            let _ = (title, message, copy, keep, cancel);
            None
        }
    }

    pub async fn edit_text(title: String, initial: String, chinese: bool) -> Option<String> {
        #[cfg(windows)]
        {
            return on_dialog_thread(move || crate::backend::edit_text(&title, &initial, chinese))
                .await
                .flatten();
        }
        #[cfg(not(windows))]
        {
            let _ = (title, initial, chinese);
            None
        }
    }

    pub async fn prompt_text(
        title: &str,
        initial: &str,
        secure: bool,
        chinese: bool,
    ) -> Option<String> {
        #[cfg(windows)]
        {
            let (title, initial) = (title.to_owned(), initial.to_owned());
            return on_dialog_thread(move || {
                crate::backend::prompt_text(&title, &initial, secure, chinese)
            })
            .await
            .flatten();
        }
        #[cfg(not(windows))]
        {
            let _ = (title, initial, secure, chinese);
            None
        }
    }

    pub async fn choose_apps(chinese: bool) -> Vec<String> {
        #[cfg(windows)]
        {
            return on_dialog_thread(move || crate::backend::choose_apps(chinese))
                .await
                .unwrap_or_default();
        }
        #[cfg(not(windows))]
        {
            let _ = chinese;
            Vec::new()
        }
    }

    pub fn accessibility_is_trusted() -> bool {
        cfg!(windows)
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
