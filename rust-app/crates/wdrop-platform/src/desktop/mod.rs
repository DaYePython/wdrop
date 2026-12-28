use crate::{LoginItemStatus, backend};
use gpui::Window;
use std::path::{Path, PathBuf};
use url::Url;

mod clipboard;
mod dialogs;
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
mod native;
mod preferences;
mod status;
mod updates;
mod window;

pub use clipboard::*;
pub use dialogs::*;
pub use native::{MenuAnchor, StatusItem};
#[cfg(windows)]
pub use updates::UpdateAgentGuard;
pub use updates::VerifiedUpdateFlow;
pub use window::{CardDrag, PromptFocus};

#[derive(Clone, Copy, Debug, Default)]
pub struct Platform;

impl Platform {
    pub fn prefers_reduced_motion() -> bool {
        backend::prefers_reduced_motion()
    }

    pub fn app_data_directory() -> Option<PathBuf> {
        #[cfg(windows)]
        let root = dirs::data_local_dir()?;
        #[cfg(target_os = "linux")]
        let root = dirs::data_dir()?;
        Some(root.join(option_env!("WDROP_APP_DATA_DIRECTORY")?))
    }

    pub fn present_welcome(window: &Window) {
        Self::present_manager(window);
    }

    pub fn login_item_status() -> LoginItemStatus {
        backend::login_item_status()
    }

    pub fn set_login_item_enabled(enabled: bool) -> Result<(), String> {
        backend::set_login_item_enabled(enabled)
    }

    pub fn open_login_items_settings() {
        backend::open_login_items_settings();
    }

    pub fn show_urls(urls: &[String], reveal: bool) -> bool {
        let mut opened = false;
        for url in urls {
            let path = to_path(url);
            let target = if reveal {
                path.parent().unwrap_or(&path)
            } else {
                &path
            };
            if open::that(target).is_ok() {
                opened = true;
            }
        }
        opened
    }

    pub fn app_info(key: &str) -> Option<String> {
        match key {
            "CFBundleName" => Some("wdrop".into()),
            "CFBundleShortVersionString" => Some(
                option_env!("WDROP_UPDATE_VERSION")
                    .unwrap_or(env!("CARGO_PKG_VERSION"))
                    .into(),
            ),
            "CFBundleVersion" => option_env!("WDROP_BUILD").map(str::to_owned),
            _ => None,
        }
    }

    pub fn bundle_identifier() -> Option<String> {
        None
    }

    pub fn launched_at_login() -> bool {
        false
    }
}

fn to_path(url: &str) -> PathBuf {
    if let Ok(parsed) = Url::parse(url)
        && let Ok(path) = parsed.to_file_path()
    {
        return path;
    }
    PathBuf::from(url.strip_prefix("file://").unwrap_or(url))
}

pub fn copy_item(source: &std::path::Path, destination: &std::path::Path) -> std::io::Result<()> {
    if source.is_dir() {
        copy_directory(source, destination)
    } else {
        std::fs::copy(source, destination).map(|_| ())
    }
}

fn copy_directory(source: &std::path::Path, destination: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(destination)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let target = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_directory(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}
