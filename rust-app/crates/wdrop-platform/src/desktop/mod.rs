use crate::{LoginItemStatus, backend};
use gpui::Window;
use std::path::Path;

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
pub use updates::VerifiedUpdateFlow;
pub use window::{CardDrag, PromptFocus};

#[derive(Clone, Copy, Debug, Default)]
pub struct Platform;

impl Platform {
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
            let path = url.strip_prefix("file://").unwrap_or(url);
            let target = if reveal {
                Path::new(path).parent().unwrap_or(Path::new(path))
            } else {
                Path::new(path)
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
            "CFBundleShortVersionString" => Some(env!("CARGO_PKG_VERSION").into()),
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
