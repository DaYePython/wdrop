pub(super) use crate::platform::control_symbol;
use crate::platform::symbol_canvas;
use gpui::{div, prelude::*, px, rgb, rgba};
pub(super) use wdrop_platform::SymbolWeight;

pub(super) fn sheet_surface_color(is_dark: bool) -> gpui::Rgba {
    if is_dark {
        rgba(0x202124e0)
    } else {
        rgba(0xffffffe0)
    }
}

pub(super) fn card_fill_color(is_dark: bool) -> gpui::Rgba {
    if is_dark {
        rgb(0x2c2c2e)
    } else {
        rgb(0xffffff)
    }
}

pub(super) fn card_header_color(is_dark: bool) -> gpui::Rgba {
    if is_dark {
        rgb(0x343434)
    } else {
        rgb(0xf1f1f3)
    }
}

pub(super) fn card_border_color(is_dark: bool) -> gpui::Rgba {
    if is_dark {
        rgba(0xffffff1a)
    } else {
        rgba(0x00000014)
    }
}

pub(super) fn primary_text_color(is_dark: bool) -> gpui::Rgba {
    if is_dark {
        rgb(0xf2f2f2)
    } else {
        rgb(0x202124)
    }
}

pub(super) fn secondary_text_color(is_dark: bool) -> gpui::Rgba {
    if is_dark {
        rgb(0xa6a6aa)
    } else {
        rgb(0x76767a)
    }
}

pub(super) fn tab_track_color(is_dark: bool) -> gpui::Rgba {
    if is_dark {
        rgba(0x7676804d)
    } else {
        rgba(0x76768024)
    }
}

pub(super) fn selected_tab_color(is_dark: bool) -> gpui::Rgba {
    if is_dark {
        rgba(0xffffff38)
    } else {
        rgb(0xffffff)
    }
}

pub(crate) fn symbol(name: &'static str, color: u32, edge: f32) -> gpui::Div {
    // The slot includes the SF Symbol's optical margins. Keep the glyph at its native size.
    let points = (edge * 0.85 * 2.).round() / 2.;
    let weight = if edge <= 16. {
        SymbolWeight::Medium
    } else {
        SymbolWeight::Regular
    };
    sized_symbol(name, rgb(color), edge, points, weight)
}

pub(super) fn sized_symbol(
    name: &'static str,
    tint: gpui::Rgba,
    edge: f32,
    points: f32,
    weight: SymbolWeight,
) -> gpui::Div {
    div()
        .size(px(edge))
        .flex_shrink_0()
        .text_color(tint)
        .opacity(tint.a)
        .child(symbol_canvas(name, points, weight).size_full())
}

pub(super) fn tinted_symbol(name: &'static str, tint: gpui::Rgba, edge: f32) -> gpui::Div {
    symbol(name, u32::from(tint) >> 8, edge).opacity(tint.a)
}
