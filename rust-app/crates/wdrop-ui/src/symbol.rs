//! Cross-platform rendering of the bundled SF Symbols catalog.
//!
//! Every platform draws the exact same SVG documents from
//! `wdrop-platform-api::symbols`. Icon size is expressed in typographic points
//! like SF Symbols, aligned by optical ink bounds rather than raw canvas edges.

use crate::SymbolWeight;
use gpui::{Bounds, Canvas, Pixels, RenderImage, canvas, point, prelude::*, px, size};
use image::{Frame, RgbaImage};
use resvg::{tiny_skia, usvg};
use std::{cell::RefCell, collections::HashMap, sync::Arc};
use wdrop_platform::symbols;

pub(crate) fn control_symbol(name: &'static str, points: u8, weight: SymbolWeight) -> Canvas<()> {
    symbol_canvas(name, f32::from(points), weight)
        .w(px(f32::from(points) + 2.))
        .h(px(16.))
}

pub(crate) fn symbol_canvas(name: &'static str, points: f32, weight: SymbolWeight) -> Canvas<()> {
    rotated_symbol_canvas(name, points, weight, 0.)
}

pub(crate) fn rotated_symbol_canvas(
    name: &'static str,
    points: f32,
    weight: SymbolWeight,
    degrees: f32,
) -> Canvas<()> {
    type CacheKey = (&'static str, u32, u32, SymbolWeight, u32, u32);
    thread_local! {
        static CACHE: RefCell<HashMap<CacheKey, Option<Arc<RenderImage>>>> = RefCell::new(HashMap::new());
    }
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| {
            let scale = window.scale_factor();
            let rgba = window.text_style().color.to_rgb();
            let r = (rgba.r * 255.).round() as u8;
            let g = (rgba.g * 255.).round() as u8;
            let b = (rgba.b * 255.).round() as u8;
            let packed_rgb = u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b);
            let key = (
                name,
                packed_rgb,
                points.to_bits(),
                weight,
                scale.to_bits(),
                degrees.to_bits(),
            );
            let cached = CACHE.with(|cache| cache.borrow().get(&key).cloned());
            let image = match cached {
                Some(entry) => entry,
                None => {
                    let rendered = render_icon(name, points, weight, scale, [r, g, b], degrees);
                    CACHE.with(|cache| cache.borrow_mut().insert(key, rendered.clone()));
                    rendered
                }
            };
            if let Some(image) = image {
                let logical_w = image.size(0).width.0 as f32 / scale;
                let logical_h = image.size(0).height.0 as f32 / scale;
                let origin = bounds.center() - point(px(logical_w / 2.), px(logical_h / 2.));
                let rect = Bounds::new(origin, size(px(logical_w), px(logical_h)));
                let _ = window.paint_image(rect, Default::default(), image, 0, false);
            }
        },
    )
    .flex_shrink_0()
}

fn render_icon(
    name: &str,
    points: f32,
    weight: SymbolWeight,
    scale: f32,
    rgb: [u8; 3],
    degrees: f32,
) -> Option<Arc<RenderImage>> {
    let canonical = if symbols::svg_bytes(name).is_some() {
        symbols::canonical_name(name)
    } else {
        "questionmark.app"
    };
    let bytes = symbols::svg_bytes(canonical)?;
    let ([ink_x, ink_y, ink_w, ink_h], native_height_per_point) = symbols::metrics(canonical)?;
    if ink_w <= 0. || ink_h <= 0. {
        return None;
    }
    // Match the native optical height for `points` typographic points.
    let unit_scale = points * native_height_per_point / ink_h;
    let extra = symbols::stroke_extra(weight);
    let margin_svg = extra / 2. + 0.75;
    // Render a square buffer centered on the optical ink center so any
    // outline drawn by `control_symbol` stays centered on its container.
    let half_svg = ((ink_w.max(ink_h) * 1.42) / 2. + margin_svg).max(1.);
    let center_x = ink_x + ink_w / 2.;
    let center_y = ink_y + ink_h / 2.;
    let pixel_scale = scale * unit_scale;
    let pixel_edge = ((2. * half_svg * pixel_scale).ceil() as u32).max(1);

    let text = std::str::from_utf8(bytes).ok()?;
    let hex = format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]);
    let replacement = if extra > 0. {
        format!(
            "fill=\"{hex}\" stroke=\"{hex}\" stroke-width=\"{extra:.2}\" stroke-linejoin=\"round\""
        )
    } else {
        format!("fill=\"{hex}\"")
    };
    let tinted = text.replace("fill=\"currentColor\"", &replacement);
    let options = usvg::Options::default();
    let tree = usvg::Tree::from_data(tinted.as_bytes(), &options).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(pixel_edge, pixel_edge)?;
    // In pixel space the top-left is (0, 0). Map the optical center to the
    // canvas center (`half_svg * pixel_scale`), applying optional rotation
    // around the optical center in SVG units.
    let transform =
        tiny_skia::Transform::from_translate(half_svg * pixel_scale, half_svg * pixel_scale)
            .pre_rotate(degrees)
            .pre_scale(pixel_scale, pixel_scale)
            .pre_translate(-center_x, -center_y);
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    // GPUI's sprite atlas expects straight-alpha BGRA bytes (`paint_image`
    // multiplies RGB by source alpha during compositing).
    let mut bgra = Vec::with_capacity((pixel_edge * pixel_edge * 4) as usize);
    for pixel in pixmap.pixels() {
        bgra.push(rgb[2]);
        bgra.push(rgb[1]);
        bgra.push(rgb[0]);
        bgra.push(pixel.alpha());
    }
    let buffer = RgbaImage::from_raw(pixel_edge, pixel_edge, bgra)?;
    Some(Arc::new(RenderImage::new(vec![Frame::new(buffer)])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rendered_icons_share_a_centered_canvas_and_color() {
        for name in [
            "gearshape",
            "magnifyingglass",
            "pin",
            "doc.on.doc",
            "square.and.pencil",
        ] {
            let image = render_icon(name, 14., SymbolWeight::Medium, 2., [10, 20, 30], 0.).unwrap();
            let edge = image.size(0).width.0 as usize;
            assert_eq!(edge, image.size(0).height.0 as usize);
            let bytes = image.as_bytes(0).unwrap();
            let (mut min_x, mut min_y, mut max_x, mut max_y) = (edge, edge, 0usize, 0usize);
            for y in 0..edge {
                for x in 0..edge {
                    let pixel = &bytes[(y * edge + x) * 4..(y * edge + x) * 4 + 4];
                    if pixel[3] > 0 {
                        min_x = min_x.min(x);
                        min_y = min_y.min(y);
                        max_x = max_x.max(x);
                        max_y = max_y.max(y);
                        assert_eq!([pixel[0], pixel[1], pixel[2]], [30, 20, 10]);
                    }
                }
            }
            assert!(min_x < max_x && min_y < max_y, "{name} is blank");
            let cx = (min_x + max_x) as f32 / 2.0 / edge as f32;
            let cy = (min_y + max_y) as f32 / 2.0 / edge as f32;
            assert!(
                (cx - 0.5).abs() < 0.08,
                "{name} not horizontally centered: cx={cx} bounds={min_x}..{max_x}/{edge}"
            );
            assert!(
                (cy - 0.5).abs() < 0.08,
                "{name} not vertically centered: cy={cy} bounds={min_y}..{max_y}/{edge}"
            );
        }
    }

    #[test]
    fn legacy_aliases_render_identically_to_canonical_names() {
        let legacy =
            render_icon("doc.on.doc", 14., SymbolWeight::Regular, 2., [0, 0, 0], 0.).unwrap();
        let canonical = render_icon(
            "document.on.document",
            14.,
            SymbolWeight::Regular,
            2.,
            [0, 0, 0],
            0.,
        )
        .unwrap();
        assert_eq!(legacy.as_bytes(0), canonical.as_bytes(0));
    }

    #[test]
    fn heavier_weights_have_more_ink() {
        let regular = render_icon(
            "chevron.down",
            14.,
            SymbolWeight::Regular,
            2.,
            [0, 0, 0],
            0.,
        )
        .unwrap();
        let bold = render_icon("chevron.down", 14., SymbolWeight::Bold, 2., [0, 0, 0], 0.).unwrap();
        let mass = |image: &RenderImage| {
            image
                .as_bytes(0)
                .unwrap()
                .chunks_exact(4)
                .map(|p| u64::from(p[3]))
                .sum::<u64>()
        };
        assert!(mass(&bold) > mass(&regular) * 11 / 10);
    }

    #[test]
    fn quarter_turn_swaps_visible_bounds() {
        let box_ink = |degrees: f32| {
            let image = render_icon(
                "chevron.right",
                14.,
                SymbolWeight::Regular,
                2.,
                [0, 0, 0],
                degrees,
            )
            .unwrap();
            let w = image.size(0).width.0 as u32;
            let bytes = image.as_bytes(0).unwrap();
            let (mut min_x, mut min_y, mut max_x, mut max_y) = (w, w, 0u32, 0u32);
            for y in 0..w {
                for x in 0..w {
                    if bytes[((y * w + x) * 4 + 3) as usize] > 0 {
                        min_x = min_x.min(x);
                        min_y = min_y.min(y);
                        max_x = max_x.max(x);
                        max_y = max_y.max(y);
                    }
                }
            }
            (max_x - min_x, max_y - min_y)
        };
        let (w0, h0) = box_ink(0.);
        let (w90, h90) = box_ink(90.);
        assert!(w0 < h0, "right chevron is taller than wide");
        assert!((w90 as i32 - h0 as i32).abs() <= 2);
        assert!((h90 as i32 - w0 as i32).abs() <= 2);
    }
}
