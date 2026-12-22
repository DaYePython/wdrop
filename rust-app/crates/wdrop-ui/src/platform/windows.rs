use crate::{SheetWindow, SymbolWeight, theme};
use gpui::{
    Context, Window, WindowAppearance, WindowBackgroundAppearance, WindowKind, WindowOptions, div,
    prelude::*, px,
};
use std::time::Duration;

pub(crate) const SOURCE_ICON: (f32, f32, f32, f32) = (24., 8., 8., 40.);

struct StartupNotice(&'static str);

impl Render for StartupNotice {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        div()
            .w(window.bounds().size.width)
            .flex()
            .justify_center()
            .pt(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(36.))
                    .px(px(16.))
                    .rounded_full()
                    .shadow_md()
                    .bg(theme::card_fill_color(dark))
                    .border_1()
                    .border_color(theme::card_border_color(dark))
                    .text_color(theme::primary_text_color(dark))
                    .text_size(px(14.))
                    .child(theme::symbol("checkmark", 0x16a36a, 16.))
                    .child(self.0),
            )
    }
}

pub(crate) fn show_startup_notice(sheet: &mut SheetWindow, cx: &mut Context<SheetWindow>) {
    if sheet.notice.is_some() {
        return;
    }
    let message = if sheet.chinese {
        "wdrop 已启动"
    } else {
        "wdrop is running"
    };
    if sheet.shown {
        sheet.show_notice_text(message.to_owned(), cx);
        return;
    }
    let options = WindowOptions {
        titlebar: None,
        kind: WindowKind::PopUp,
        show: false,
        focus: false,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let handle = match cx.open_window(options, |_, cx| cx.new(|_| StartupNotice(message))) {
        Ok(handle) => handle,
        Err(error) => {
            eprintln!("无法创建启动提示：{error}");
            return;
        }
    };
    let _ = handle.update(cx, |_, window, _| {
        if let Err(error) = wdrop_platform::present_startup_notice(window, 204., 68.) {
            eprintln!("无法显示启动提示：{error}");
            window.remove_window();
        } else {
            window.refresh();
        }
    });
    cx.spawn(async move |_, cx| {
        cx.background_executor().timer(Duration::from_secs(2)).await;
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    })
    .detach();
}

pub(crate) fn source_application_name(source_app: &str) -> Option<String> {
    wdrop_platform::Platform::source_application_name(source_app)
}

pub(crate) fn login_approval(chinese: bool) -> (&'static str, &'static str) {
    if chinese {
        (
            "系统已限制 wdrop 登录启动。请在 Windows 设置 → 应用 → 启动中检查，或联系管理员。",
            "打开启动应用设置",
        )
    } else {
        (
            "Windows has disabled wdrop at login. Check Settings → Apps → Startup or contact your administrator.",
            "Open Startup Apps Settings",
        )
    }
}

pub(crate) fn control_symbol(name: &'static str, points: u8, _weight: SymbolWeight) -> gpui::Div {
    symbol_canvas(name, f32::from(points), SymbolWeight::Medium)
        .w(px(f32::from(points) + 2.))
        .h(px(16.))
}

pub(crate) fn symbol_canvas(name: &'static str, points: f32, _weight: SymbolWeight) -> gpui::Div {
    div()
        .w(px(points + 2.))
        .h(px(16.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .font_family("Segoe MDL2 Assets")
        .text_size(px(points))
        .child(windows_symbol_glyph(name).to_string())
}

fn windows_symbol_glyph(name: &str) -> char {
    let code = match name {
        "gearshape" | "gearshape.fill" | "gearshape.2" => 0xe713,
        "menubar.rectangle" | "menubar.dock.rectangle" => 0xe90e,
        "doc.on.clipboard" => 0xe77f,
        "tray" => 0xe7b8,
        "tray.and.arrow.down" => 0xe896,
        "tray.full" => 0xe8f1,
        "internaldrive" => 0xe8f1,
        "externaldrive" => 0xe88e,
        "power" => 0xe7e8,
        "accessibility" => 0xe776,
        "minus.circle" => 0xe738,
        "questionmark.app" => 0xe897,
        "app.dashed" => 0xecaa,
        "folder.fill" => 0xe8d5,
        "folder.badge.plus" => 0xe8f4,
        "folder.badge.minus" => 0xecc9,
        "clock.arrow.circlepath" => 0xe81c,
        "arrow.triangle.2.circlepath" => 0xe895,
        "arrow.up.to.line" => 0xe898,
        "arrow.up.left.and.arrow.down.right" => 0xe740,
        "arrow.up.forward.square" | "macwindow" => 0xe8a7,
        "hand.raised" | "hand.wave.fill" => 0xe7e3,
        "sparkles" => 0xe734,
        "wand.and.stars" => 0xea80,
        "server.rack" => 0xe968,
        "network" => 0xe774,
        "key" | "key.fill" => 0xe8d7,
        "dot.radiowaves.left.and.right" => 0xe701,
        "wifi.slash" => 0xeb5e,
        "terminal" => 0xe756,
        "curlybraces" => 0xe943,
        "square.stack.3d.up" => 0xe81e,
        "tag.slash" => 0xe8ec,
        "questionmark.circle.fill" => 0xe897,
        "list.bullet.rectangle" | "list.bullet" => 0xe8fd,
        "cpu" => 0xe950,
        "app.connected.to.app.below.fill" | "link" => 0xe71b,
        "magnifyingglass" => 0xe721,
        "ellipsis" => 0xe712,
        "chevron.down" => 0xe70d,
        "chevron.up" => 0xe70e,
        "chevron.left" => 0xe76b,
        "chevron.right" => 0xe76c,
        "chevron.up.chevron.down" | "arrow.up.arrow.down" => 0xe8cb,
        "checkmark.circle.fill" | "checkmark" => 0xe73e,
        "xmark" | "xmark.circle.fill" => 0xe711,
        "plus" => 0xe710,
        "trash" | "trash.fill" => 0xe74d,
        "pin" | "pin.fill" => 0xe718,
        "tag" => 0xe8ec,
        "iphone" => 0xe8ea,
        "line.3.horizontal.decrease.circle" | "line.3.horizontal.decrease.circle.fill" => 0xe71c,
        "slider.horizontal.3" => 0xe71c,
        "clock" | "clock.fill" => 0xe823,
        "timer" => 0xe916,
        "number" => 0x0023,
        "pencil" => 0xe70f,
        "eye" => 0xe7b3,
        "eye.slash" => 0xe8f7,
        "lock.fill" => 0xe72e,
        "doc.on.doc" => 0xe8c8,
        "arrow.uturn.backward" => 0xe72b,
        "arrow.turn.up.right" | "square.and.arrow.up" => 0xe72d,
        "photo" | "photo.fill" => 0xe91b,
        "film" => 0xe8b2,
        "waveform" => 0xe8d6,
        "doc" | "doc.text" | "doc.richtext" => 0xe8a5,
        "tablecells" | "square.grid.2x2" => 0xe80a,
        "rectangle.on.rectangle" | "sidebar.trailing" => 0xe8a9,
        "chevron.left.forwardslash.chevron.right" => 0xe943,
        "archivebox" => 0xe7b8,
        "shippingbox" => 0xe7c1,
        "text.alignleft" | "textformat" => 0xe8d2,
        "paintpalette" => 0xe790,
        "app" => 0xe71d,
        "exclamationmark.triangle" | "exclamationmark.triangle.fill" => 0xe7ba,
        "pause.fill" | "pause.circle.fill" => 0xe769,
        "scissors" => 0xe8c6,
        "folder" | "folder.badge.questionmark" => 0xe8b7,
        "square.and.pencil" => 0xe70f,
        "cursorarrow.motionlines" => 0xe962,
        _ => 0xecaa,
    };
    char::from_u32(code).unwrap_or('\u{e8a5}')
}

#[cfg(test)]
mod windows_symbol_tests {
    #[test]
    fn windows_symbols_have_visible_font_glyphs() {
        for name in [
            "magnifyingglass",
            "gearshape",
            "doc.on.clipboard",
            "chevron.down",
            "photo",
            "folder.badge.questionmark",
            "tray",
            "slider.horizontal.3",
            "folder.badge.minus",
            "clock",
            "timer",
            "number",
            "externaldrive",
            "pencil",
        ] {
            assert!(!super::windows_symbol_glyph(name).is_whitespace());
        }
    }

    #[test]
    fn screenshot_settings_and_toolbar_symbols_have_specific_glyphs() {
        for (name, expected) in [
            ("power", 0xe7e8),
            ("menubar.rectangle", 0xe90e),
            ("gearshape.2", 0xe713),
            ("arrow.up.to.line", 0xe898),
            ("arrow.up.left.and.arrow.down.right", 0xe740),
            ("arrow.up.forward.square", 0xe8a7),
            ("accessibility", 0xe776),
            ("minus.circle", 0xe738),
            ("folder.badge.plus", 0xe8f4),
            ("folder.badge.minus", 0xecc9),
            ("questionmark.app", 0xe897),
            ("folder.fill", 0xe8d5),
            ("clock.arrow.circlepath", 0xe81c),
            ("arrow.triangle.2.circlepath", 0xe895),
            ("app.dashed", 0xecaa),
            ("number", 0x0023),
            ("timer", 0xe916),
            ("server.rack", 0xe968),
            ("network", 0xe774),
            ("key", 0xe8d7),
            ("key.fill", 0xe8d7),
            ("dot.radiowaves.left.and.right", 0xe701),
            ("square.stack.3d.up", 0xe81e),
            ("tag.slash", 0xe8ec),
            ("wand.and.stars", 0xea80),
            ("terminal", 0xe756),
            ("curlybraces", 0xe943),
            ("questionmark.circle.fill", 0xe897),
            ("pause.circle.fill", 0xe769),
            ("clock.fill", 0xe823),
            ("wifi.slash", 0xeb5e),
        ] {
            assert_eq!(
                u32::from(super::windows_symbol_glyph(name)),
                expected,
                "{name}"
            );
        }
    }
}
