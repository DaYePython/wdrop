//! Shared SF Symbols catalog for native AppKit views.
//!
//! Uses the exact same bundled SVG files and optical metrics as GPUI rendering
//! (`wdrop_platform_api::symbols`), so native cards, drop targets and drag
//! fallbacks match every other surface on all platforms.

use objc2::{AnyThread, rc::Retained};
use objc2_app_kit::{
    NSBitmapFormat, NSBitmapImageRep, NSColor, NSColorSpace, NSCompositingOperation,
    NSGraphicsContext, NSImage,
};
use objc2_foundation::{NSData, NSPoint, NSRect, NSSize, ns_string};
use std::{cell::RefCell, collections::HashMap};
use wdrop_platform_api::{SymbolWeight, symbols};

/// Render `name` at `points` typographic points tinted with packed `0xRRGGBB`.
pub fn tinted_image(
    name: &str,
    points: f32,
    weight: SymbolWeight,
    color: u32,
) -> Option<Retained<NSImage>> {
    type Key = (String, u32, u32, u32);
    thread_local! {
        static CACHE: RefCell<HashMap<Key, Option<Retained<NSImage>>>> = RefCell::new(HashMap::new());
    }
    let key = (
        symbols::canonical_name(name).to_owned(),
        points.to_bits(),
        weight as u32,
        color,
    );
    if let Some(cached) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return cached;
    }
    let image = render(name, points, weight, color);
    CACHE.with(|c| c.borrow_mut().insert(key, image.clone()));
    image
}

/// Render `name` at `points` typographic points with an `NSColor` tint.
pub fn image_with_color(
    name: &str,
    points: f32,
    weight: SymbolWeight,
    color: &NSColor,
) -> Option<Retained<NSImage>> {
    // Dynamic system colors (e.g. secondaryLabelColor) are catalog colors and
    // must be resolved in a concrete color space before reading RGB channels.
    let resolved = color
        .colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())
        .unwrap_or_else(|| {
            use objc2::Message;
            color.retain()
        });
    let color = &*resolved;
    let mut r: f64 = 0.0;
    let mut g: f64 = 0.0;
    let mut b: f64 = 0.0;
    let mut a: f64 = 0.0;
    // SAFETY: the four pointers point to valid stack floats.
    unsafe { color.getRed_green_blue_alpha(&mut r, &mut g, &mut b, &mut a) };
    let _ = a;
    let packed = ((r.clamp(0., 1.) * 255.).round() as u32) << 16
        | ((g.clamp(0., 1.) * 255.).round() as u32) << 8
        | ((b.clamp(0., 1.) * 255.).round() as u32);
    tinted_image(name, points, weight, packed)
}

fn render(name: &str, points: f32, weight: SymbolWeight, color: u32) -> Option<Retained<NSImage>> {
    let canonical = if symbols::svg_bytes(name).is_some() {
        symbols::canonical_name(name)
    } else {
        "questionmark.app"
    };
    let bytes = symbols::svg_bytes(canonical)?;
    let ([ink_x, ink_y, ink_w, ink_h], height_per_point) = symbols::metrics(canonical)?;
    if ink_w <= 0. || ink_h <= 0. {
        return None;
    }
    // Apply the same weight stroke and tint encoding used by GPUI's symbol.rs.
    let extra = symbols::stroke_extra(weight);
    let hex = format!("#{:06x}", color & 0xff_ffff);
    let replacement = if extra > 0. {
        format!(
            "fill=\"{hex}\" stroke=\"{hex}\" stroke-width=\"{extra:.2}\" stroke-linejoin=\"round\""
        )
    } else {
        format!("fill=\"{hex}\"")
    };
    let text = std::str::from_utf8(bytes).ok()?;
    let tinted = text.replace("fill=\"currentColor\"", &replacement);
    let source = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(tinted.as_bytes()))?;
    let svg_size = source.size();
    if svg_size.width <= 0. || svg_size.height <= 0. {
        return None;
    }
    let unit_scale = f64::from(points * height_per_point) / f64::from(ink_h);
    let margin_svg = f64::from(extra) * 0.5 + 0.75;
    let half_svg = (f64::from(ink_w.max(ink_h)) * 0.5 * 1.42 + margin_svg).max(1.);
    let canvas_edge = (2. * half_svg * unit_scale).ceil().max(2.);
    let canvas_size = NSSize::new(canvas_edge, canvas_edge);
    let backing_px = (canvas_edge * 2.).round() as isize;
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            backing_px,
            backing_px,
            8,
            4,
            true,
            false,
            ns_string!("NSCalibratedRGBColorSpace"),
            NSBitmapFormat(0),
            0,
            32,
        )
    }?;
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&context));
    let cg_context = context.CGContext();
    objc2_core_graphics::CGContext::scale_ctm(Some(&cg_context), 2., 2.);
    let draw_w = svg_size.width * unit_scale;
    let draw_h = svg_size.height * unit_scale;
    let cx_svg = f64::from(ink_x) + f64::from(ink_w) * 0.5;
    let cy_svg = f64::from(ink_y) + f64::from(ink_h) * 0.5;
    let origin_x = canvas_edge * 0.5 - cx_svg * unit_scale;
    let origin_y = if context.isFlipped() {
        canvas_edge * 0.5 - cy_svg * unit_scale
    } else {
        canvas_edge * 0.5 + cy_svg * unit_scale - draw_h
    };
    source.drawInRect_fromRect_operation_fraction(
        NSRect::new(
            NSPoint::new(origin_x, origin_y),
            NSSize::new(draw_w, draw_h),
        ),
        NSRect::new(NSPoint::new(0., 0.), svg_size),
        NSCompositingOperation::SourceOver,
        1.0,
    );
    NSGraphicsContext::restoreGraphicsState_class();
    NSGraphicsContext::setCurrentContext(None);
    let image = NSImage::initWithSize(NSImage::alloc(), canvas_size);
    image.addRepresentation(&rep);
    Some(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_graphics::{CGColorSpace, CGContext, CGImageAlphaInfo, CGImageByteOrderInfo};

    #[test]
    fn renders_centered_and_tinted_symbols() {
        for name in [
            "chevron.down",
            "gearshape",
            "line.3.horizontal.decrease.circle",
        ] {
            let img = tinted_image(name, 20., SymbolWeight::Medium, 0xcc2020).expect("render");
            let size = img.size();
            let edge = (size.width * 2.).round() as usize;
            let space = CGColorSpace::new_device_rgb().unwrap();
            let mut pixels = vec![0u8; edge * edge * 4];
            let cg = unsafe {
                objc2_core_graphics::CGBitmapContextCreate(
                    pixels.as_mut_ptr().cast(),
                    edge,
                    edge,
                    8,
                    edge * 4,
                    Some(&space),
                    CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0,
                )
            }
            .unwrap();
            let mut rect = NSRect::new(NSPoint::new(0., 0.), size);
            let source =
                unsafe { img.CGImageForProposedRect_context_hints(&mut rect, None, None) }.unwrap();
            CGContext::draw_image(
                Some(&cg),
                NSRect::new(NSPoint::new(0., 0.), NSSize::new(edge as f64, edge as f64)),
                Some(&source),
            );
            let mut ink = 0u64;
            let (mut sum_x, mut sum_y) = (0.0f64, 0.0f64);
            for y in 0..edge {
                for x in 0..edge {
                    let alpha = u64::from(pixels[(y * edge + x) * 4 + 3]);
                    ink += alpha;
                    sum_x += alpha as f64 * x as f64;
                    sum_y += alpha as f64 * y as f64;
                }
            }
            assert!(ink > 0, "{name} produced no pixels");
            let center_x = sum_x / ink as f64 / edge as f64;
            let center_y = sum_y / ink as f64 / edge as f64;
            assert!((center_x - 0.5).abs() < 0.04, "{name} center_x={center_x}");
            assert!((center_y - 0.5).abs() < 0.04, "{name} center_y={center_y}");
            let mid = (edge / 2) * edge * 4;
            let red_max = pixels[mid..mid + edge * 4]
                .chunks_exact(4)
                .map(|p| p[2])
                .max()
                .unwrap_or(0);
            assert!(red_max > 150, "{name} should be tinted red, got {red_max}");
        }
    }
}
