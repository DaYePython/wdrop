//! ImageIO handles format detection, subsampling and frame timing for both preview surfaces.
use super::{DatabaseReader, MediaTarget, matches_item, rasterize};
use gpui::RenderImage;
use objc2_core_foundation::{
    CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CFURL,
};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSData, NSString};
use objc2_image_io::*;
use objc2_uniform_type_identifiers::{UTType, UTTypeImage};
use rusqlite::{Connection, OpenFlags};
use std::{
    os::macos::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use wdrop_persistence::ItemSummary;

pub(super) const THUMBNAIL: usize = 480;
pub(super) const LARGE: usize = 4096;
const CANDIDATES: [&str; 5] = [
    "com.compuserve.gif",
    "org.webmproject.webp",
    "public.webp",
    "public.png",
    "public.image",
];

pub(crate) struct Bitmap(pub(crate) CFRetained<CGImage>);
// SAFETY: Only immutable, eagerly decoded CGImages leave the background decoder.
unsafe impl Send for Bitmap {}

impl Bitmap {
    pub(super) fn render(&self) -> Option<Arc<RenderImage>> {
        rasterize(&self.0, LARGE)
    }
}

pub(crate) struct Poster {
    pub(crate) bitmap: Bitmap,
    pub(super) pixels: Option<(usize, usize)>,
    pub(crate) animation: Option<Arc<Animation>>,
}

#[derive(Debug)]
pub(crate) struct Animation {
    database: PathBuf,
    item: ItemSummary,
}

// A single owner moves this non-incremental source between background jobs.
// No mutable input, shared decoder, or open SQLite transaction crosses frames.
pub(super) struct ImageSource {
    source: CFRetained<CGImageSource>,
    count: usize,
    index: usize,
    animated: bool,
}
// SAFETY: ImageIO may be used on any thread. All access is serialized by ownership.
unsafe impl Send for ImageSource {}

pub(super) fn is_local_file(path: &Path) -> bool {
    const SF_DATALESS: u32 = 0x4000_0000;
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.st_flags() & SF_DATALESS == 0)
}

fn is_image(kind: &str) -> bool {
    kind == "public.webp"
        || UTType::typeWithIdentifier(&NSString::from_str(kind))
            .is_some_and(|ty| ty.conformsToType(unsafe { UTTypeImage }))
}

fn property(properties: &CFDictionary, key: &CFString) -> Option<CFRetained<CFType>> {
    // SAFETY: ImageIO property dictionaries have CFString keys and CFType values.
    unsafe { properties.cast_unchecked::<CFString, CFType>() }.get(key)
}

fn number(properties: &CFDictionary, key: &CFString) -> Option<f64> {
    property(properties, key)?
        .downcast_ref::<CFNumber>()?
        .as_f64()
}

fn frame_duration(properties: &CFDictionary) -> Duration {
    // SAFETY: All keys are immutable ImageIO exports available on macOS 14.
    let keys = unsafe {
        [
            (
                kCGImagePropertyGIFDictionary,
                kCGImagePropertyGIFUnclampedDelayTime,
                kCGImagePropertyGIFDelayTime,
            ),
            (
                kCGImagePropertyPNGDictionary,
                kCGImagePropertyAPNGUnclampedDelayTime,
                kCGImagePropertyAPNGDelayTime,
            ),
            (
                kCGImagePropertyWebPDictionary,
                kCGImagePropertyWebPUnclampedDelayTime,
                kCGImagePropertyWebPDelayTime,
            ),
        ]
    };
    keys.into_iter()
        .find_map(|(group, raw, adjusted)| {
            let values = property(properties, group)?;
            let dict = values.downcast_ref::<CFDictionary>()?;
            number(dict, raw).or_else(|| number(dict, adjusted))
        })
        .filter(|delay| *delay > 0.0 && delay.is_finite())
        .and_then(|delay| Duration::try_from_secs_f64(delay.max(1.0 / 60.0)).ok())
        .unwrap_or(Duration::from_millis(100))
}

fn pixel_limit(edge: usize, pixels: Option<(usize, usize)>, depth: f64) -> usize {
    let Some((width, height)) = pixels.filter(|_| edge > THUMBNAIL) else {
        return edge;
    };
    let budget = if depth > 8. { 3_500_000. } else { 7_000_000. };
    let scale = (budget / (width as f64 * height as f64)).sqrt().min(1.);
    ((width.max(height) as f64 * scale) as usize).clamp(1, edge)
}

impl ImageSource {
    fn new(source: CFRetained<CGImageSource>) -> Option<Self> {
        // SAFETY: This is a complete non-incremental ImageIO source.
        let (kind, count) = unsafe { (source.r#type()?.to_string(), source.count()) };
        if count == 0 || !is_image(&kind) {
            return None;
        }
        let animated = count > 1
            && matches!(
                kind.as_str(),
                "com.compuserve.gif" | "org.webmproject.webp" | "public.webp" | "public.png"
            );
        Some(Self {
            source,
            count,
            index: 0,
            animated,
        })
    }

    fn from_file(path: &Path) -> Option<Self> {
        if !is_local_file(path) {
            return None;
        }
        let url = CFURL::from_file_path(path)?;
        // SAFETY: ImageIO expects a CFBoolean for the cache option.
        unsafe {
            let options =
                CFDictionary::from_slices(&[kCGImageSourceShouldCache], &[CFBoolean::new(false)]);
            Self::new(CGImageSource::with_url(&url, Some(options.as_opaque()))?)
        }
    }

    pub(super) fn from_data(bytes: Vec<u8>) -> Option<Self> {
        let data = NSData::from_vec(bytes);
        // SAFETY: Immutable NSData bridges to CFData and the cache option is a CFBoolean.
        unsafe {
            let options =
                CFDictionary::from_slices(&[kCGImageSourceShouldCache], &[CFBoolean::new(false)]);
            Self::new(CGImageSource::with_data(
                (*data).as_ref(),
                Some(options.as_opaque()),
            )?)
        }
    }

    pub(super) fn next(
        &mut self,
        edge: usize,
    ) -> Option<(Bitmap, Duration, Option<(usize, usize)>)> {
        // SAFETY: index is always below count. The source owns its data. ImageIO
        // expects Boolean flags and a number for the maximum pixel dimension.
        unsafe {
            let properties = self.source.properties_at_index(self.index, None)?;
            let pixels = number(&properties, kCGImagePropertyPixelWidth)
                .zip(number(&properties, kCGImagePropertyPixelHeight))
                .map(|(w, h)| (w as usize, h as usize))
                .filter(|&(w, h)| w > 0 && h > 0);
            let depth = number(&properties, kCGImagePropertyDepth).unwrap_or(8.);
            let limit = CFNumber::new_isize(pixel_limit(edge, pixels, depth) as isize);
            let yes = CFBoolean::new(true);
            let options = CFDictionary::<CFString, CFType>::from_slices(
                &[
                    kCGImageSourceCreateThumbnailFromImageAlways,
                    kCGImageSourceCreateThumbnailWithTransform,
                    kCGImageSourceShouldCacheImmediately,
                    kCGImageSourceThumbnailMaxPixelSize,
                ],
                &[yes, yes, yes, &limit],
            );
            let image = self
                .source
                .thumbnail_at_index(self.index, Some(options.as_opaque()))?;
            self.index = (self.index + 1) % self.count;
            Some((Bitmap(image), frame_duration(&properties), pixels))
        }
    }
}

struct Format {
    item_index: i64,
    position: i64,
    kind: String,
}

impl Format {
    fn load(&self, db: &Connection, row: i64) -> Option<ImageSource> {
        let data = db
            .query_row(
                "SELECT data FROM representation WHERE itemRowID=? AND itemIndex=? AND position=?",
                [row, self.item_index, self.position],
                |r| r.get(0),
            )
            .ok()?;
        ImageSource::from_data(data)
    }
}

// Read metadata before loading a BLOB. A second pasteboard item is a separate picture.
fn first_image(db: &Connection, row: i64) -> Option<Vec<Format>> {
    let mut query = db
        .prepare(
            "SELECT itemIndex, position, type FROM representation
         WHERE itemRowID=? ORDER BY itemIndex, position",
        )
        .ok()?;
    let mut formats = Vec::<Format>::new();
    let mut rows = query.query([row]).ok()?;
    while let Some(value) = rows.next().ok()? {
        let index = value.get(0).ok()?;
        if formats
            .first()
            .is_some_and(|first| first.item_index != index)
        {
            break;
        }
        let kind: String = value.get(2).ok()?;
        if is_image(&kind) {
            formats.push(Format {
                item_index: index,
                position: value.get(1).ok()?,
                kind,
            });
        }
    }
    Some(formats)
}

fn may_play(db: &Connection, item: &ItemSummary) -> bool {
    if item.is_stack {
        return false;
    }
    db.query_row(
        "SELECT NOT isPreviewOnly AND (kind='image' OR
            (kind='file' AND lower(coalesce(lastKnownPath, title)) LIKE '%.apng'))
         FROM item WHERE rowID=?",
        [item.row_id],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

impl Animation {
    pub(super) fn open(&self) -> Option<ImageSource> {
        let mut db = reader(&self.database)?;
        let db = db.transaction().ok()?;
        let item = &self.item;
        if !matches_item(&db, item) || !may_play(&db, item) {
            return None;
        }
        if item.is_file {
            let path = DatabaseReader::preview_file_path(&db, self.database.parent()?, item.row_id)
                .ok()?;
            return ImageSource::from_file(&path).filter(|source| source.animated);
        }
        let formats = first_image(&db, item.row_id)?;
        for kind in CANDIDATES {
            for format in formats.iter().filter(|format| format.kind == kind) {
                if let Some(source) = format
                    .load(&db, item.row_id)
                    .filter(|source| source.animated)
                {
                    return Some(source);
                }
            }
        }
        None
    }
}

pub(super) fn reader(database: &Path) -> Option<Connection> {
    Connection::open_with_flags(
        database,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()
}

pub(crate) fn large_poster(database: &Path, item: &ItemSummary) -> Option<Poster> {
    if item.is_stack || !(item.is_file || item.kind == "image") {
        return None;
    }
    objc2::rc::autoreleasepool(|_| {
        let mut db = reader(database)?;
        let db = db.transaction().ok()?;
        if !matches_item(&db, item) {
            return None;
        }
        poster(&db, database, item, item.row_id, MediaTarget::Preview)
    })
}

pub(super) fn poster(
    db: &Connection,
    database: &Path,
    item: &ItemSummary,
    row: i64,
    target: MediaTarget,
) -> Option<Poster> {
    let file = item.is_file || item.is_stack;
    let (mut source, alternate) = if file {
        let kind: String = db
            .query_row("SELECT kind FROM item WHERE rowID=?", [row], |r| r.get(0))
            .ok()?;
        if !matches!(kind.as_str(), "image" | "file") {
            return None;
        }
        let path = DatabaseReader::preview_file_path(db, database.parent()?, row).ok()?;
        (ImageSource::from_file(&path)?, false)
    } else {
        let formats = first_image(db, row)?;
        let (first, remaining) = formats.split_first()?;
        let source = first.load(db, row)?;
        // A copied still often has both TIFF and PNG representations. Only the large
        // preview needs a definite answer before handing the poster to Live Text.
        let alternate = !source.animated
            && remaining.iter().any(|format| {
                CANDIDATES.contains(&format.kind.as_str())
                    && (target != MediaTarget::Preview
                        || format.load(db, row).is_some_and(|other| other.animated))
            });
        (source, alternate)
    };
    let edge = match target {
        MediaTarget::List => 64,
        MediaTarget::Preview => LARGE,
        _ if file => 240,
        _ => THUMBNAIL,
    };
    let (bitmap, _, pixels) = source.next(edge)?;
    let animation = (target != MediaTarget::List
        && (alternate || source.animated)
        && may_play(db, item))
    .then(|| {
        Arc::new(Animation {
            database: database.to_owned(),
            item: item.clone(),
        })
    });
    Some(Poster {
        bitmap,
        pixels,
        animation,
    })
}
