use super::AppInfo;
use crate::{Platform, SymbolWeight, card_media};
use gpui::{Bounds, Canvas, Pixels, Point, RenderImage, canvas, point, prelude::*, px};
use std::{cell::RefCell, collections::HashMap, sync::Arc};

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
    symbol_canvas(name, f32::from(points), weight)
        .w(px(f32::from(points) + 2.))
        .h(px(16.))
}

pub(crate) fn symbol_canvas(name: &'static str, points: f32, weight: SymbolWeight) -> Canvas<()> {
    type Icon = (Arc<RenderImage>, Point<Pixels>);
    type Symbols = HashMap<(&'static str, u32, u32, SymbolWeight, u32), Option<Icon>>;
    thread_local! { static CACHE: RefCell<Symbols> = RefCell::default(); }
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let color = u32::from(window.text_style().color.to_rgb()) >> 8;
            let scale = window.scale_factor();
            let icon = CACHE.with_borrow_mut(|cache| {
                cache
                    .entry((name, color, points.to_bits(), weight, scale.to_bits()))
                    .or_insert_with(|| {
                        let symbol = Platform::control_symbol(name, color, points, weight)?;
                        let mut size = symbol.size();
                        // AppKit's optical center is measured from the bottom left.
                        let center = symbol.alignmentRect().mid();
                        let anchor =
                            point(px(center.x as f32), px((size.height - center.y) as f32));
                        size.width *= f64::from(scale);
                        size.height *= f64::from(scale);
                        Some((card_media::sized_image(&symbol, size)?, anchor))
                    })
                    .clone()
            });
            if let Some((image, anchor)) = icon {
                let size = image.size(0).map(|v| px(v.0 as f32 / scale));
                let rect = Bounds::new(bounds.center() - anchor, size)
                    .map_origin(|v| (v * scale).round() / scale);
                let _ = window.paint_image(rect, Default::default(), image, 0, false);
            }
        },
    )
    .flex_shrink_0()
}
