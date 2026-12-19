#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::*;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::*;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(crate) use linux::*;

#[derive(Default)]
pub(crate) struct AppInfo {
    pub name: Option<String>,
    pub image: Option<std::sync::Arc<gpui::RenderImage>>,
}

#[cfg(not(target_os = "macos"))]
pub(crate) const TRANSPARENT_TITLEBAR: bool = false;

#[cfg(not(target_os = "macos"))]
pub(crate) fn paste_hint(chinese: bool) -> &'static str {
    if chinese {
        "已复制。按 Ctrl+V 粘贴。"
    } else {
        "Copied. Press Ctrl+V to paste."
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn app_info(id: &str) -> AppInfo {
    let name = source_application_name(id).or_else(|| Some(id.to_owned()));
    AppInfo {
        name,
        image: crate::Platform::source_application_icon(id).map(|(icon, _)| icon),
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn storage_summary(chinese: bool) -> &'static str {
    if chinese {
        "wdrop 在此设备上占用的空间。"
    } else {
        "Space used by wdrop on this device."
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn tray_label(chinese: bool) -> &'static str {
    if chinese {
        "在系统托盘显示图标"
    } else {
        "Show icon in system tray"
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn reveal_label(chinese: bool) -> &'static str {
    if chinese {
        "打开所在文件夹"
    } else {
        "Open containing folder"
    }
}
