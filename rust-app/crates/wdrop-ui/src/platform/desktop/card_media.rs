//! Cross-platform card media loader.
//!
//! macOS keeps its ImageIO/Core Graphics implementation.  Other platforms use the
//! `image` crate for the common raster formats and skip native app icons.

use super::*;
use gpui::{App, HighlightStyle, IntoElement, RenderImage, RenderOnce, Rgba, Window, img};
use image::{Frame, RgbaImage};
use rusqlite::{Connection, OpenFlags};
use std::{ops::Range, path::Path, sync::Arc};
use wdrop_domain::Zone;
use wdrop_persistence::{DatabaseReader, ItemSummary};
use wdrop_platform::Platform;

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

#[derive(gpui::IntoElement)]
pub(crate) struct PreviewImage {
    poster: Arc<RenderImage>,
}

impl CardMedia {
    pub(crate) fn preview_image(&self, _hovered: bool, _large: bool) -> Option<PreviewImage> {
        Some(PreviewImage {
            poster: self.thumbnail.clone()?,
        })
    }
}

impl RenderOnce for PreviewImage {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        img(self.poster).size_full()
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum MediaTarget {
    Sheet,
    Grid(Zone),
    List,
    Inspector,
    Preview,
}

pub(super) fn needed(item: &ItemSummary) -> bool {
    source_id(item).is_some()
        || item.is_file
        || item.is_stack
        || matches!(item.kind.as_str(), "image" | "link" | "richText")
}

fn source_id(item: &ItemSummary) -> Option<&str> {
    item.source_app.as_deref().filter(|id| {
        !id.starts_with("agent.") && *id != "com.apple.is-remote-clipboard" && !id.is_empty()
    })
}

pub(super) fn load(database: &Path, item: &ItemSummary) -> CardMedia {
    load_media(database, item, MediaTarget::Sheet)
}

pub(super) fn load_media(database: &Path, item: &ItemSummary, target: MediaTarget) -> CardMedia {
    let mut media = CardMedia::default();
    if item.is_sensitive && matches!(target, MediaTarget::Grid(_) | MediaTarget::List) {
        return media;
    }
    if matches!(
        target,
        MediaTarget::Sheet | MediaTarget::Grid(Zone::Clipboard) | MediaTarget::List
    ) && let Some(source) = source_id(item)
        && let Some((icon, tint)) = Platform::source_application_icon(source)
    {
        media.app_icon = Some(icon);
        media.tint = tint;
    }
    if item.is_file
        || item.is_stack
        || item.kind == "image"
        || (matches!(target, MediaTarget::Sheet | MediaTarget::Grid(_))
            && matches!(item.kind.as_str(), "link" | "richText"))
    {
        read_preview(database, item, &mut media, target);
    }
    media
}

pub(super) fn matches_item(db: &Connection, item: &ItemSummary) -> bool {
    if let Some(id) = item.id {
        return db
            .query_row(
                "SELECT 1 FROM item WHERE rowID=? AND id=? AND isSensitive=? AND CAST(createdAt AS TEXT)=? AND kind=? AND title=?",
                rusqlite::params![
                    item.row_id,
                    id.as_bytes(),
                    item.is_sensitive,
                    item.created_at,
                    item.kind,
                    item.title
                ],
                |_| Ok(()),
            )
            .is_ok();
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
    let mut db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let tx = db.transaction().ok()?;
    if !matches_item(&tx, item) {
        return None;
    }
    if item.is_file || item.is_stack {
        let id = if item.is_stack {
            let members = if target == MediaTarget::Sheet {
                "SELECT count(*),min(rowID) FROM item WHERE parentRowID=?"
            } else {
                "SELECT count(*),min(CASE WHEN isSensitive=0 THEN rowID END) FROM item WHERE parentRowID=?"
            };
            let (count, first): (i64, Option<i64>) = tx
                .query_row(members, [item.row_id], |row| Ok((row.get(0)?, row.get(1)?)))
                .ok()?;
            media.file_count = usize::try_from(count).ok()?;
            first?
        } else {
            item.row_id
        };
        let edge = if target == MediaTarget::Preview {
            4096
        } else {
            240
        };
        media.thumbnail = file_thumbnail(&tx, database.parent()?, id, edge);
    } else if item.kind == "richText" {
        let data: Vec<u8> = tx
            .query_row(
                "SELECT data FROM representation WHERE itemRowID=?1 AND type='public.rtf' AND (SELECT COUNT(DISTINCT itemIndex) FROM representation WHERE itemRowID=?1 AND type IN ('public.utf8-plain-text','public.utf16-plain-text','public.utf16-external-plain-text','public.plain-text','public.url','public.rtf','com.apple.flat-rtfd','public.html'))=1 ORDER BY itemIndex,position LIMIT 1",
                [item.row_id],
                |row| row.get(0),
            )
            .ok()?;
        let text = String::from_utf8_lossy(&data);
        if !text.trim_start().starts_with("{\\rtf") {
            media.rich = Some(RichText {
                text: text.into_owned(),
                styles: Vec::new(),
            });
        }
    } else if item.kind == "link" {
        let url = gpui::http_client::Url::parse(&item.search_text).ok()?;
        let bytes: Vec<u8> = tx
            .query_row(
                "SELECT data FROM siteIcon WHERE host=? AND length(data)>0",
                [url.host_str()?],
                |row| row.get(0),
            )
            .ok()?;
        media.thumbnail = decode(bytes, 52).map(|(image, _)| image);
    } else if item.kind == "image" {
        let edge = match target {
            MediaTarget::List => 64,
            MediaTarget::Preview | MediaTarget::Inspector => 4096,
            _ => 480,
        };
        let bytes = tx
            .query_row(
                "SELECT data FROM representation WHERE itemRowID=?1 AND type IN ('public.png','public.jpeg','public.tiff','public.heic','com.compuserve.gif','org.webmproject.webp','public.webp','com.microsoft.bmp') ORDER BY itemIndex,position LIMIT 1",
                [item.row_id],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .ok()
            .or_else(|| {
                DatabaseReader::preview_file_path(&tx, database.parent()?, item.row_id)
                    .ok()
                    .and_then(|path| std::fs::read(path).ok())
            })?;
        media.thumbnail = decode(bytes, edge).map(|(image, _)| image);
        media.pixels = media.thumbnail.as_ref().and_then(|image| {
            let size = image.size(0);
            Some((size.width.0 as usize, size.height.0 as usize))
        });
    }
    Some(())
}

fn file_thumbnail(db: &Connection, root: &Path, id: i64, edge: usize) -> Option<Arc<RenderImage>> {
    let path = DatabaseReader::preview_file_path(db, root, id).ok()?;
    if !path.is_absolute() || !path.is_file() {
        return None;
    }
    decode(std::fs::read(path).ok()?, edge).map(|(image, _)| image)
}

pub(super) fn decode(data: Vec<u8>, edge: usize) -> Option<(Arc<RenderImage>, (usize, usize))> {
    let image = image::load_from_memory(&data).ok()?;
    let (width, height) = (image.width() as usize, image.height() as usize);
    let scale = (edge as f64 / width.max(height) as f64).min(1.);
    let width = ((width as f64 * scale).round() as u32).max(1);
    let height = ((height as f64 * scale).round() as u32).max(1);
    let resized = image.resize(width, height, image::imageops::FilterType::Lanczos3);
    let buffer = resized.to_rgba8();
    let (width, height) = (buffer.width(), buffer.height());
    let render = RenderImage::new(vec![Frame::new(RgbaImage::from_raw(
        width,
        height,
        buffer.into_raw(),
    )?)]);
    Some((Arc::new(render), (width as usize, height as usize)))
}
