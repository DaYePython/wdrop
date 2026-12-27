use super::AppInfo;
use crate::{SymbolWeight, card_media};
use gpui::Canvas;

pub(crate) const SOURCE_ICON: (f32, f32, f32, f32) = (60., -18., -4., 46.);
pub(crate) const TRANSPARENT_TITLEBAR: bool = true;

pub(crate) fn paste_hint(_: bool) -> &'static str {
    "Copied. Press ⌘V to paste."
}

pub(crate) fn source_application_name(_source_app: &str) -> Option<String> {
    None
}

pub(crate) fn tray_label(_: bool) -> &'static str {
    "Show icon in menu bar"
}
pub(crate) fn storage_summary(_: bool) -> &'static str {
    "The space wdrop uses on this Mac."
}
pub(crate) fn reveal_label(_: bool) -> &'static str {
    "Show in Finder"
}
pub(crate) fn login_approval(_: bool) -> (&'static str, &'static str) {
    (
        "To open wdrop at login, allow it in System Settings → General → Login Items.",
        "Open Login Items Settings",
    )
}

pub(crate) fn app_info(id: &str) -> AppInfo {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSFileManager, NSString};
    let workspace = NSWorkspace::sharedWorkspace();
    let Some(path) = workspace
        .URLForApplicationWithBundleIdentifier(&NSString::from_str(id))
        .and_then(|url| url.path())
    else {
        return AppInfo::default();
    };
    let name = NSFileManager::defaultManager()
        .displayNameAtPath(&path)
        .to_string();
    let image = card_media::native_image(&workspace.iconForFile(&path), 52);
    AppInfo {
        name: Some(name.strip_suffix(".app").unwrap_or(&name).to_owned()),
        image,
    }
}

pub(crate) fn control_symbol(name: &'static str, points: u8, weight: SymbolWeight) -> Canvas<()> {
    crate::symbol::control_symbol(name, points, weight)
}

pub(crate) fn symbol_canvas(name: &'static str, points: f32, weight: SymbolWeight) -> Canvas<()> {
    crate::symbol::symbol_canvas(name, points, weight)
}
