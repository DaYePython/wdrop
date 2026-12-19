//! Cross-platform card media loader.
//!
//! macOS keeps its ImageIO/Core Graphics implementation.  Other platforms use the
//! `image` crate for the common raster formats and skip native app icons.

use super::*;
use gpui::{
    App, Context, HighlightStyle, IntoElement, RenderImage, RenderOnce, Rgba, Task, Window, img,
};
use image::{
    AnimationDecoder, Frame, Frames, ImageDecoder, ImageFormat, Limits, RgbaImage,
    codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder},
};
use rusqlite::{Connection, OpenFlags};
use std::{
    io::Cursor,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::Duration,
};
use wdrop_domain::Zone;
use wdrop_persistence::{DatabaseReader, ItemSummary};
use wdrop_platform::Platform;

const ANIMATION_EDGE: usize = 480;

#[derive(Clone, Debug, Default)]
pub(super) struct CardMedia {
    pub app_icon: Option<Arc<RenderImage>>,
    pub tint: Option<Rgba>,
    pub thumbnail: Option<Arc<RenderImage>>,
    animation: Option<Arc<AnimationSource>>,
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
    animation: Option<Arc<AnimationSource>>,
    hover: bool,
}

impl CardMedia {
    pub(crate) fn preview_image(&self, hovered: bool, large: bool) -> Option<PreviewImage> {
        Some(PreviewImage {
            poster: self.thumbnail.clone()?,
            animation: self.animation.clone().filter(|_| hovered || large),
            hover: !large,
        })
    }
}

struct AnimationPlayer {
    frame: Option<Arc<RenderImage>>,
    _playback: Task<()>,
}

#[derive(Clone, Debug)]
struct AnimationSource {
    database: PathBuf,
    item: ItemSummary,
    source: AnimationData,
}

#[derive(Clone, Debug)]
enum AnimationData {
    File(PathBuf),
    Representation { item_index: i64, position: i64 },
}

struct AnimationFrame {
    image: Arc<RenderImage>,
    delay: Duration,
}

impl RenderOnce for PreviewImage {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            poster,
            animation,
            hover,
        } = self;
        let mut image = poster;
        if let Some(animation) = animation {
            let player = window.use_keyed_state(
                ("animation", image.id.0),
                cx,
                |_, cx: &mut Context<AnimationPlayer>| {
                    let weak = cx.weak_entity();
                    cx.on_release(|player, cx| {
                        if let Some(frame) = player.frame.take() {
                            cx.drop_image(frame, None);
                        }
                    })
                    .detach();
                    AnimationPlayer {
                        frame: None,
                        _playback: play_animation(animation, hover, cx, move |image, cx| {
                            weak.update(cx, |player, cx| {
                                if let Some(old) = player.frame.take() {
                                    cx.drop_image(old, None);
                                }
                                player.frame = Some(image);
                                cx.notify();
                            })
                            .is_ok()
                        }),
                    }
                },
            );
            if let Some(frame) = &player.read(cx).frame {
                image = frame.clone();
            }
        }
        img(image).size_full().object_fit(gpui::ObjectFit::Contain)
    }
}

fn play_animation(
    source: Arc<AnimationSource>,
    hover: bool,
    cx: &mut Context<AnimationPlayer>,
    mut display: impl FnMut(Arc<RenderImage>, &mut gpui::AsyncApp) -> bool + 'static,
) -> Task<()> {
    cx.spawn(async move |_, cx| {
        let executor = cx.background_executor().clone();
        if hover {
            executor.timer(Duration::from_secs(1)).await;
        }
        let Some(frames) = start_animation(source, ANIMATION_EDGE) else {
            return;
        };
        while let Ok(frame) = frames.recv().await {
            if !display(frame.image, cx) {
                return;
            }
            executor.timer(frame.delay).await;
        }
    })
}

fn start_animation(
    source: Arc<AnimationSource>,
    edge: usize,
) -> Option<async_channel::Receiver<AnimationFrame>> {
    let (sender, receiver) = async_channel::bounded(1);
    thread::Builder::new()
        .name("wdrop-image-animation".into())
        .spawn(move || {
            let Some(data) = source.read() else {
                return;
            };
            let mut frame_count = 0usize;
            loop {
                let Some(frames) = animation_frames(data.clone()) else {
                    return;
                };
                for frame in frames {
                    let Ok(frame) = frame else {
                        return;
                    };
                    frame_count += 1;
                    let delay = Duration::from(frame.delay()).max(Duration::from_millis(16));
                    let Some(image) = render_animation_frame(frame, edge) else {
                        return;
                    };
                    if sender
                        .send_blocking(AnimationFrame { image, delay })
                        .is_err()
                    {
                        return;
                    }
                }
                if frame_count <= 1 {
                    return;
                }
            }
        })
        .ok()?;
    Some(receiver)
}

impl AnimationSource {
    fn read(&self) -> Option<Vec<u8>> {
        match &self.source {
            AnimationData::File(path) => std::fs::read(path).ok(),
            AnimationData::Representation {
                item_index,
                position,
            } => {
                let mut db =
                    Connection::open_with_flags(&self.database, OpenFlags::SQLITE_OPEN_READ_ONLY)
                        .ok()?;
                let tx = db.transaction().ok()?;
                if !matches_item(&tx, &self.item) {
                    return None;
                }
                tx.query_row(
                    "SELECT data FROM representation WHERE itemRowID=? AND itemIndex=? AND position=?",
                    rusqlite::params![self.item.row_id, item_index, position],
                    |row| row.get(0),
                )
                .ok()
            }
        }
    }
}

fn animation_frames(data: Vec<u8>) -> Option<Frames<'static>> {
    match image::guess_format(&data).ok()? {
        ImageFormat::Gif => {
            let mut decoder = GifDecoder::new(Cursor::new(data)).ok()?;
            decoder.set_limits(animation_limits()).ok()?;
            Some(decoder.into_frames())
        }
        ImageFormat::Png => {
            let mut decoder = PngDecoder::new(Cursor::new(data)).ok()?;
            decoder.set_limits(animation_limits()).ok()?;
            if !decoder.is_apng().ok()? {
                return None;
            }
            Some(decoder.apng().ok()?.into_frames())
        }
        ImageFormat::WebP => {
            let mut decoder = WebPDecoder::new(Cursor::new(data)).ok()?;
            decoder.set_limits(animation_limits()).ok()?;
            decoder.has_animation().then(|| decoder.into_frames())
        }
        _ => None,
    }
}

fn animation_limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(32 * 1024 * 1024);
    limits
}

fn render_animation_frame(frame: Frame, edge: usize) -> Option<Arc<RenderImage>> {
    let image = image::DynamicImage::ImageRgba8(frame.into_buffer());
    let scale = (edge as f64 / image.width().max(image.height()) as f64).min(1.);
    let width = ((image.width() as f64 * scale).round() as u32).max(1);
    let height = ((image.height() as f64 * scale).round() as u32).max(1);
    let buffer = image
        .resize(width, height, image::imageops::FilterType::Lanczos3)
        .to_rgba8();
    let (width, height) = (buffer.width(), buffer.height());
    let mut pixels = buffer.into_raw();
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let buffer = RgbaImage::from_raw(width, height, pixels)?;
    Some(Arc::new(RenderImage::new(vec![Frame::new(buffer)])))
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
        let path = DatabaseReader::preview_file_path(&tx, database.parent()?, id).ok()?;
        if !path.is_absolute() || !path.is_file() {
            return None;
        }
        let bytes = std::fs::read(&path).ok()?;
        media.thumbnail = decode(bytes.clone(), edge).map(|(image, _)| image);
        if !item.is_stack && target != MediaTarget::List && is_animated_image(&bytes) {
            media.animation = Some(Arc::new(AnimationSource {
                database: database.to_owned(),
                item: item.clone(),
                source: AnimationData::File(path),
            }));
        }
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
        let representation = tx
            .query_row(
                "SELECT itemIndex, position, data FROM representation WHERE itemRowID=?1 AND type IN ('public.png','public.jpeg','public.tiff','public.heic','com.compuserve.gif','org.webmproject.webp','public.webp','com.microsoft.bmp') ORDER BY itemIndex,position LIMIT 1",
                [item.row_id],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, Vec<u8>>(2)?)),
            )
            .ok();
        let (bytes, animation_data) = if let Some((item_index, position, bytes)) = representation {
            (
                bytes,
                AnimationData::Representation {
                    item_index,
                    position,
                },
            )
        } else {
            let path =
                DatabaseReader::preview_file_path(&tx, database.parent()?, item.row_id).ok()?;
            let bytes = std::fs::read(&path).ok()?;
            (bytes, AnimationData::File(path))
        };
        media.thumbnail = decode(bytes.clone(), edge).map(|(image, _)| image);
        if target != MediaTarget::List && is_animated_image(&bytes) {
            media.animation = Some(Arc::new(AnimationSource {
                database: database.to_owned(),
                item: item.clone(),
                source: animation_data,
            }));
        }
        media.pixels = media.thumbnail.as_ref().and_then(|image| {
            let size = image.size(0);
            Some((size.width.0 as usize, size.height.0 as usize))
        });
    }
    Some(())
}

fn is_animated_image(data: &[u8]) -> bool {
    match image::guess_format(data).ok() {
        Some(ImageFormat::Gif) => true,
        Some(ImageFormat::Png) => PngDecoder::new(Cursor::new(data))
            .ok()
            .and_then(|decoder| decoder.is_apng().ok())
            .unwrap_or(false),
        Some(ImageFormat::WebP) => WebPDecoder::new(Cursor::new(data))
            .ok()
            .is_some_and(|decoder| decoder.has_animation()),
        _ => false,
    }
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
    let mut pixels = buffer.into_raw();
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let render = RenderImage::new(vec![Frame::new(RgbaImage::from_raw(
        width, height, pixels,
    )?)]);
    Some((Arc::new(render), (width as usize, height as usize)))
}

#[cfg(test)]
mod tests {
    use super::{load, start_animation};
    use image::codecs::gif::GifEncoder;
    use image::{Delay, Frame, Rgba, RgbaImage};
    use std::fs;
    use std::time::Duration;
    use tempfile::tempdir;
    use wdrop_domain::{StorageMode, Zone};
    use wdrop_persistence::{DatabaseReader, DatabaseWriter, Representation};

    fn gif() -> Vec<u8> {
        let mut bytes = Vec::new();
        let frames = [([255, 0, 0, 255], 100), ([0, 0, 255, 255], 200)].map(|(color, delay)| {
            Frame::from_parts(
                RgbaImage::from_pixel(16, 8, Rgba(color)),
                0,
                0,
                Delay::from_numer_denom_ms(delay, 1),
            )
        });
        GifEncoder::new(&mut bytes).encode_frames(frames).unwrap();
        bytes
    }

    #[test]
    fn gif_content_plays_when_the_type_and_file_extension_say_jpeg() {
        let directory = tempdir().unwrap();
        let database = directory.path().join("store/wdrop.sqlite");
        let writer = DatabaseWriter::open(&database).unwrap();
        let bytes = gif();
        writer
            .save_clipboard(
                &[Representation {
                    item_index: 0,
                    type_id: "public.jpeg".into(),
                    data: bytes.clone(),
                }],
                None,
                None,
            )
            .unwrap()
            .unwrap();
        let mislabeled_file = directory.path().join("animation.jpg");
        fs::write(&mislabeled_file, &bytes).unwrap();
        writer
            .import_files(
                std::slice::from_ref(&mislabeled_file),
                Zone::Shelf,
                StorageMode::Reference,
                None,
            )
            .unwrap();
        drop(writer);

        let reader = DatabaseReader::open(&database).unwrap();
        let clipboard = reader.recent_items("clipboard", 1).unwrap().remove(0);
        let file = reader.recent_items("shelf", 1).unwrap().remove(0);
        for item in [clipboard, file] {
            let media = load(&database, &item);
            let source = media.animation.expect("detect animation from GIF bytes");
            let frames = start_animation(source, 480).unwrap();
            let first = frames.recv_blocking().unwrap();
            let second = frames.recv_blocking().unwrap();
            let repeated = frames.recv_blocking().unwrap();
            assert_eq!(first.delay, Duration::from_millis(100));
            assert_eq!(second.delay, Duration::from_millis(200));
            assert_eq!(first.image.as_bytes(0).unwrap()[..4], [0, 0, 255, 255]);
            assert_eq!(second.image.as_bytes(0).unwrap()[..4], [255, 0, 0, 255]);
            assert_eq!(repeated.image.as_bytes(0).unwrap()[..4], [0, 0, 255, 255]);
        }
    }
}
