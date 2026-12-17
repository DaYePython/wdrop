use super::controls::accent_fill;
use crate::{card_media, secondary_text_color, symbol};
use gpui::{AnyElement, Div, ObjectFit, RenderImage, div, img, prelude::*, px};
use std::sync::Arc;

pub(super) fn tile(name: &'static str, dark: bool) -> Div {
    div()
        .size(px(26.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(7.))
        .bg(accent_fill(dark))
        .child(crate::sized_symbol(
            name,
            super::accent(dark),
            16.,
            13.,
            crate::SymbolWeight::Medium,
        ))
}

pub(crate) fn product_icon() -> Div {
    // A standalone Cargo executable inherits the icon of its containing folder.
    thread_local! {
        static ICON: Option<Arc<RenderImage>> = card_media::decode(
            include_bytes!("../../../../../Design/Icons/app-icon-1024-masked.png").to_vec(), 168,
        ).map(|(image, _)| image);
    }
    div()
        .flex_shrink_0()
        .when_some(ICON.with(Clone::clone), |el, image| {
            el.child(img(image).size_full().object_fit(ObjectFit::Contain))
        })
}

#[derive(gpui::IntoElement)]
pub(super) struct IgnoredApp {
    pub bundle_id: String,
    pub dark: bool,
}

#[derive(Default)]
struct AppInfo {
    name: Option<String>,
    image: Option<Arc<RenderImage>>,
}

impl RenderOnce for IgnoredApp {
    fn render(self, window: &mut gpui::Window, cx: &mut gpui::App) -> impl IntoElement {
        let entry = window.use_state(cx, |_, cx: &mut gpui::Context<AppInfo>| {
            cx.on_release(|info, cx| {
                if let Some(icon) = info.image.take() {
                    cx.drop_image(icon, None);
                }
            })
            .detach();
            app_info(&self.bundle_id)
        });
        let app = entry.read(cx);
        let icon: AnyElement = match &app.image {
            Some(image) => img(image.clone())
                .size(px(26.))
                .flex_shrink_0()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => symbol(
                "app.dashed",
                if self.dark { 0xa6a6aa } else { 0x76767a },
                21.,
            )
            .into_any_element(),
        };
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .size(px(26.))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .child(icon),
            )
            .child(
                div()
                    .truncate()
                    .when(app.name.is_none(), |text| {
                        text.text_color(secondary_text_color(self.dark))
                    })
                    .child(app.name.clone().unwrap_or(self.bundle_id)),
            )
    }
}

#[cfg(target_os = "macos")]
fn app_info(id: &str) -> AppInfo {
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

#[cfg(not(target_os = "macos"))]
fn app_info(id: &str) -> AppInfo {
    AppInfo {
        name: Some(id.to_owned()),
        image: None,
    }
}
