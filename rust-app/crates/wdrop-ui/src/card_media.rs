//! Background-only card media reads. Only owned Rust values cross into GPUI.
use gpui::{
    FontStyle, FontWeight, HighlightStyle, RenderImage, Rgba, StrikethroughStyle, UnderlineStyle,
    http_client::Url, px,
};
use image::{Frame, RgbaImage};
use objc2::AnyThread;
use objc2_app_kit::{
    NSAttributedStringAppKitDocumentFormats, NSBitmapImageRep, NSFont, NSFontAttributeName,
    NSFontDescriptorSymbolicTraits as Traits, NSImage, NSStrikethroughStyleAttributeName,
    NSUnderlineStyleAttributeName, NSWorkspace,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
    CGImageByteOrderInfo, CGInterpolationQuality,
};
use objc2_foundation::{
    NSAttributedString, NSData, NSNumber, NSPoint, NSRange, NSRect, NSSize, NSString,
};
use rusqlite::{Connection, OpenFlags};
use std::{
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};
use unicode_segmentation::UnicodeSegmentation;
use wdrop_domain::Zone;
use wdrop_persistence::ItemSummary;

#[derive(Clone, Debug, Default)]
pub(super) struct CardMedia {
    pub app_icon: Option<Arc<RenderImage>>,
    pub tint: Option<Rgba>,
    pub thumbnail: Option<Arc<RenderImage>>,
    pub pixels: Option<(usize, usize)>,
    pub file_count: usize,
    pub rich: Option<RichText>,
}

#[derive(Clone, Debug)]
pub(super) struct RichText {
    pub text: String,
    pub styles: Vec<(Range<usize>, HighlightStyle)>,
}

fn app_id(item: &ItemSummary) -> Option<&str> {
    item.source_app.as_deref().filter(|id| {
        !id.starts_with("agent.") && *id != "com.apple.is-remote-clipboard" && !id.is_empty()
    })
}

pub(super) fn needed(item: &ItemSummary) -> bool {
    app_id(item).is_some()
        || item.is_file
        || item.is_stack
        || matches!(item.kind.as_str(), "image" | "link" | "richText")
}

pub(super) fn load(database: &Path, item: &ItemSummary) -> CardMedia {
    load_media(database, item, MediaTarget::Sheet)
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum MediaTarget {
    Sheet,
    Grid(Zone),
    List,
    Inspector,
}

pub(super) fn load_media(database: &Path, item: &ItemSummary, target: MediaTarget) -> CardMedia {
    use MediaTarget::*;
    objc2::rc::autoreleasepool(|_| {
        let mut media = CardMedia::default();
        if item.is_sensitive && matches!(target, Grid(_) | List) {
            return media;
        }
        if matches!(target, Sheet | Grid(Zone::Clipboard) | List)
            && let Some(icon) = app_id(item).and_then(app_icon)
        {
            media.tint = average_color(&icon);
            media.app_icon = Some(icon);
        }
        if item.is_file
            || item.is_stack
            || item.kind == "image"
            || (matches!(target, Sheet | Grid(_))
                && matches!(item.kind.as_str(), "link" | "richText"))
        {
            read_preview(database, item, &mut media, target);
        }
        media
    })
}

// Always check within the same read transaction as the preview. Older databases lack UUIDs.
pub(super) fn matches_item(db: &Connection, item: &ItemSummary) -> bool {
    if let Some(id) = item.id {
        return db.query_row(
            "SELECT 1 FROM item WHERE rowID=? AND id=? AND isSensitive=? AND CAST(createdAt AS TEXT)=? AND kind=? AND title=?",
            rusqlite::params![item.row_id, id.as_bytes(), item.is_sensitive, item.created_at, item.kind, item.title],
            |_| Ok(()),
        ).is_ok();
    }
    db.query_row(
        "SELECT 1 FROM item WHERE rowID=? AND CAST(createdAt AS TEXT)=? AND kind=? AND title=? AND isSensitive=?",
        rusqlite::params![
            item.row_id,
            item.created_at,
            item.kind,
            item.title,
            item.is_sensitive
        ],
        |_| Ok(()),
    )
    .is_ok()
}

fn read_preview(
    database: &Path,
    item: &ItemSummary,
    media: &mut CardMedia,
    target: MediaTarget,
) -> Option<()> {
    let mut db = Connection::open_with_flags(
        database,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let db = db.transaction().ok()?;
    if !matches_item(&db, item) {
        return None;
    }
    if item.is_file || item.is_stack {
        let id = if item.is_stack {
            let members = if target == MediaTarget::Sheet {
                "SELECT count(*),min(rowID) FROM item WHERE parentRowID=?"
            } else {
                "SELECT count(*),min(CASE WHEN isSensitive=0 THEN rowID END) FROM item WHERE parentRowID=?"
            };
            let (count, first): (i64, Option<i64>) = db
                .query_row(members, [item.row_id], |row| Ok((row.get(0)?, row.get(1)?)))
                .ok()?;
            media.file_count = usize::try_from(count).ok()?;
            first?
        } else {
            item.row_id
        };
        media.thumbnail = file_thumbnail(&db, database.parent()?, id);
    } else if item.kind == "richText" {
        let data:Vec<u8>=db.query_row("SELECT data FROM representation WHERE itemRowID=?1 AND type='public.rtf' AND (SELECT COUNT(DISTINCT itemIndex) FROM representation WHERE itemRowID=?1 AND type IN ('public.utf8-plain-text','public.utf16-plain-text','public.utf16-external-plain-text','public.plain-text','public.url','public.rtf','com.apple.flat-rtfd','public.html'))=1 ORDER BY itemIndex,position LIMIT 1",[item.row_id],|row|row.get(0)).ok()?;
        media.rich = rich_text(data);
    } else if item.kind == "link" {
        let url = Url::parse(&item.search_text).ok()?;
        let bytes: Vec<u8> = db
            .query_row(
                "SELECT data FROM siteIcon WHERE host=? AND length(data)>0",
                [url.host_str()?],
                |r| r.get(0),
            )
            .ok()?;
        media.thumbnail = decode(bytes, 52).map(|(image, _)| image);
    } else if item.kind == "image" {
        let bytes:Vec<u8>=db.query_row("SELECT data FROM representation WHERE itemRowID=? AND type IN ('public.png','public.jpeg','public.tiff','public.heic','public.heif','public.webp','org.webmproject.webp','com.compuserve.gif','com.microsoft.bmp','public.avif','public.image') ORDER BY itemIndex,position LIMIT 1",[item.row_id],|row|row.get(0)).ok()?;
        let edge = if target == MediaTarget::List { 64 } else { 480 };
        let (image, pixels) = decode(bytes, edge)?;
        media.thumbnail = Some(image);
        media.pixels = Some(pixels);
    }
    Some(())
}

fn blob_path(root: &Path, hash: &str) -> Option<PathBuf> {
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(root.join("blobs").join(&hash[..2]).join(hash))
}

fn file_thumbnail(db: &Connection, root: &Path, id: i64) -> Option<Arc<RenderImage>> {
    let (hash, path, kind): (Option<String>, Option<String>, String) = db
        .query_row(
            "SELECT blobHash,lastKnownPath,kind FROM item WHERE rowID=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok()?;
    let path = match hash {
        Some(hash) => blob_path(root, &hash)?,
        None => PathBuf::from(path?),
    };
    if !path.is_absolute() || !path.exists() {
        return None;
    }
    let name = NSString::from_str(path.to_str()?);
    if matches!(kind.as_str(), "image" | "pdf")
        && let Some(image) = NSImage::initWithContentsOfFile(NSImage::alloc(), &name)
        && let Some(image) = native_image(&image, 240)
    {
        return Some(image);
    }
    native_image(&NSWorkspace::sharedWorkspace().iconForFile(&name), 240)
}

fn app_icon(id: &str) -> Option<Arc<RenderImage>> {
    let workspace = NSWorkspace::sharedWorkspace();
    let url = workspace.URLForApplicationWithBundleIdentifier(&NSString::from_str(id))?;
    let path = url.path()?;
    native_image(&workspace.iconForFile(&path), 120)
}

fn native_image(image: &NSImage, edge: usize) -> Option<Arc<RenderImage>> {
    let mut rect = NSRect::new(NSPoint::new(0., 0.), NSSize::new(edge as f64, edge as f64));
    // SAFETY: The suggested bounds are writable and live throughout the call; no drawing context or hints are supplied.
    let cg = unsafe { image.CGImageForProposedRect_context_hints(&mut rect, None, None) }?;
    rasterize(&cg, edge)
}

pub(super) fn decode(data: Vec<u8>, edge: usize) -> Option<(Arc<RenderImage>, (usize, usize))> {
    let rep = NSBitmapImageRep::imageRepWithData(&NSData::from_vec(data))?;
    let image = rep.CGImage()?;
    let pixels = (CGImage::width(Some(&image)), CGImage::height(Some(&image)));
    Some((rasterize(&image, edge)?, pixels))
}

fn rasterize(image: &CGImage, edge: usize) -> Option<Arc<RenderImage>> {
    let width = CGImage::width(Some(image));
    let height = CGImage::height(Some(image));
    if width == 0 || height == 0 {
        return None;
    }
    let scale = (edge as f64 / width.max(height) as f64).min(1.);
    let width = ((width as f64 * scale).round() as usize).max(1);
    let height = ((height as f64 * scale).round() as usize).max(1);
    let mut pixels = vec![0_u8; width * height * 4];
    let space = CGColorSpace::new_device_rgb()?;
    // SAFETY: The context has exclusive access to the BGRA buffer and is dropped before the buffer is read or moved.
    let context = unsafe {
        CGBitmapContextCreate(
            pixels.as_mut_ptr().cast(),
            width,
            height,
            8,
            width * 4,
            Some(&space),
            CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0,
        )
    }?;
    CGContext::set_interpolation_quality(Some(&context), CGInterpolationQuality::High);
    let bounds = NSRect::new(
        NSPoint::new(0., 0.),
        NSSize::new(width as f64, height as f64),
    );
    CGContext::draw_image(Some(&context), bounds, Some(image));
    drop(context);
    // GPUI uploads straight-alpha BGRA into the sprite atlas.
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        if alpha > 0 && alpha < 255 {
            for channel in &mut pixel[..3] {
                *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    let buffer = RgbaImage::from_raw(width as u32, height as u32, pixels)?;
    Some(Arc::new(RenderImage::new(vec![Frame::new(buffer)])))
}

fn average_color(image: &RenderImage) -> Option<Rgba> {
    let pixels = image.as_bytes(0)?;
    let mut sums = [0u64; 3];
    let mut alpha = 0;
    for bgra in pixels.chunks_exact(4) {
        let weight = u64::from(bgra[3]);
        alpha += weight;
        for (sum, &channel) in sums.iter_mut().zip(bgra) {
            *sum += weight * u64::from(channel);
        }
    }
    if alpha == 0 {
        return None;
    }
    let [b, g, r] = sums.map(|sum| sum as f32 / (alpha as f32 * 255.));
    Some(Rgba {
        r,
        g,
        b,
        a: alpha as f32 / ((pixels.len() / 4) as f32 * 255.),
    })
}

fn rich_text(data: Vec<u8>) -> Option<RichText> {
    // SAFETY: Request only the RTF payload. Document attributes are unused.
    let source = unsafe {
        NSAttributedString::initWithRTF_documentAttributes(
            NSAttributedString::alloc(),
            &NSData::from_vec(data),
            None,
        )
    }?;
    let mut text = source.string().to_string();
    if let Some((end, _)) = text.grapheme_indices(true).nth(2000) {
        text.truncate(end);
    }
    let mut styles = Vec::new();
    let mut byte = 0;
    let mut units = 0;
    while byte < text.len() {
        let mut range = NSRange::new(0, 0);
        // SAFETY: `units` is an in-bounds UTF-16 offset; `range` is an out parameter valid throughout the call.
        let attributes = unsafe { source.attributesAtIndex_effectiveRange(units, &mut range) };
        let start = byte;
        let limit = range.location.checked_add(range.length)?;
        if limit <= units {
            return None;
        }
        for ch in text[start..].chars() {
            byte += ch.len_utf8();
            units += ch.len_utf16();
            if units >= limit {
                break;
            }
        }
        // SAFETY: These immutable attribute keys are exported by AppKit for the lifetime of the process.
        let (font, underline, strike) = unsafe {
            (
                NSFontAttributeName,
                NSUnderlineStyleAttributeName,
                NSStrikethroughStyleAttributeName,
            )
        };
        let traits = attributes
            .objectForKey(font)
            .and_then(|v| v.downcast::<NSFont>().ok())
            .map(|f| f.fontDescriptor().symbolicTraits())
            .unwrap_or_else(Traits::empty);
        let enabled = |key: &NSString| {
            attributes
                .objectForKey(key)
                .and_then(|v| v.downcast::<NSNumber>().ok())
                .is_some_and(|v| v.integerValue() != 0)
        };
        let style = HighlightStyle {
            font_weight: traits
                .contains(Traits::TraitBold)
                .then_some(FontWeight::SEMIBOLD),
            font_style: traits
                .contains(Traits::TraitItalic)
                .then_some(FontStyle::Italic),
            underline: enabled(underline).then_some(UnderlineStyle {
                thickness: px(1.),
                ..Default::default()
            }),
            strikethrough: enabled(strike).then_some(StrikethroughStyle {
                thickness: px(1.),
                ..Default::default()
            }),
            ..Default::default()
        };
        if style != HighlightStyle::default() {
            styles.push((start..byte, style));
        }
    }
    (!text.is_empty()).then_some(RichText { text, styles })
}
