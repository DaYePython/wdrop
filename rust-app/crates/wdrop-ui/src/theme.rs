#[cfg(target_os = "macos")]
use crate::{Mac, card_media};
#[cfg(target_os = "macos")]
use gpui::{Bounds, Pixels, Point, RenderImage, point};
use gpui::{Canvas, canvas, div, prelude::*, px, rgb, rgba};
#[cfg(target_os = "macos")]
use std::{cell::RefCell, collections::HashMap, sync::Arc};
pub(super) use wdrop_platform_macos::SymbolWeight;

/// Render compact controls at the symbol's native aspect ratio and display scale.
#[cfg(target_os = "macos")]
pub(super) fn control_symbol(name: &'static str, points: u8, weight: SymbolWeight) -> Canvas<()> {
    symbol_canvas(name, f32::from(points), weight)
        .w(px(f32::from(points) + 2.))
        .h(px(16.))
}

#[cfg(not(target_os = "macos"))]
pub(super) fn control_symbol(_name: &'static str, points: u8, _weight: SymbolWeight) -> Canvas<()> {
    empty_symbol(f32::from(points))
}

#[cfg(target_os = "macos")]
fn symbol_canvas(name: &'static str, points: f32, weight: SymbolWeight) -> Canvas<()> {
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
                        let symbol = Mac::control_symbol(name, color, points, weight)?;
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

#[cfg(not(target_os = "macos"))]
fn symbol_canvas(_name: &'static str, points: f32, _weight: SymbolWeight) -> Canvas<()> {
    empty_symbol(points)
}

#[cfg(not(target_os = "macos"))]
fn empty_symbol(points: f32) -> Canvas<()> {
    canvas(|_, _, _| (), |_, _, _, _| ())
        .w(px(points + 2.))
        .h(px(16.))
        .flex_shrink_0()
}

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
