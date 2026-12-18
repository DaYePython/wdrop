use crate::SymbolWeight;
use gpui::{div, prelude::*, px};

pub(crate) const SOURCE_ICON: (f32, f32, f32, f32) = (24., 8., 8., 40.);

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
        "gearshape" | "gearshape.fill" => 0xe713,
        "menubar.dock.rectangle" => 0xe80f,
        "doc.on.clipboard" => 0xe77f,
        "tray.full" | "internaldrive" => 0xe8f1,
        "hand.raised" | "hand.wave.fill" => 0xe7e3,
        "sparkles" => 0xe734,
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
        "app" | "app.dashed" => 0xe71d,
        "exclamationmark.triangle" | "exclamationmark.triangle.fill" => 0xe7ba,
        "pause.fill" => 0xe769,
        "scissors" => 0xe8c6,
        "folder" | "folder.badge.questionmark" => 0xe8b7,
        "line.3.horizontal.decrease.circle" | "line.3.horizontal.decrease.circle.fill" => 0xe71c,
        "square.and.pencil" => 0xe70f,
        "cursorarrow.motionlines" => 0xe962,
        _ => 0xe8a5,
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
        ] {
            assert!(!super::windows_symbol_glyph(name).is_whitespace());
        }
    }
}
