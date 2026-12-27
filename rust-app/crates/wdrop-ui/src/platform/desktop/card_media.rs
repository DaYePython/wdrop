//! Cross-platform card media loader.
//!
//! macOS keeps its ImageIO/Core Graphics implementation.  Other platforms use the
//! `image` crate for the common raster formats and skip native app icons.

use super::*;
use gpui::{
    App, Context, FontStyle, FontWeight, HighlightStyle, IntoElement, RenderImage, RenderOnce,
    Rgba, StrikethroughStyle, Task, UnderlineStyle, Window, img, px,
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
const PREVIEW_ANIMATION_EDGE: usize = 1600;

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
    edge: usize,
}

impl CardMedia {
    pub(crate) fn is_animated(&self) -> bool {
        self.animation.is_some()
    }

    pub(crate) fn preview_image(&self, hovered: bool, large: bool) -> Option<PreviewImage> {
        Some(PreviewImage {
            poster: self.thumbnail.clone()?,
            animation: self.animation.clone().filter(|_| hovered || large),
            hover: !large,
            edge: if large {
                PREVIEW_ANIMATION_EDGE
            } else {
                ANIMATION_EDGE
            },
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
            edge,
        } = self;
        let mut image = poster;
        if let Some(animation) = animation {
            // The keyed state lives only while this element is rendered with an
            // animation, so leaving the card (or closing the preview) drops the
            // player and cancels its hover timer and decoder thread.
            let player = window.use_keyed_state(
                ("animation", ((image.id.0 as u64) << 32) | edge as u64),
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
                        _playback: play_animation(animation, hover, edge, cx, move |image, cx| {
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
    edge: usize,
    cx: &mut Context<AnimationPlayer>,
    mut display: impl FnMut(Arc<RenderImage>, &mut gpui::AsyncApp) -> bool + 'static,
) -> Task<()> {
    cx.spawn(async move |_, cx| {
        let executor = cx.background_executor().clone();
        if hover {
            executor.timer(Duration::from_secs(1)).await;
        }
        let Some(frames) = start_animation(source, edge) else {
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
        !id.starts_with("agent.")
            && *id != wdrop_domain::Item::OTHER_DEVICE_SOURCE
            && !id.is_empty()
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
        || (matches!(
            target,
            MediaTarget::Sheet | MediaTarget::Grid(_) | MediaTarget::Preview
        ) && matches!(item.kind.as_str(), "link" | "richText"))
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
        if !item.is_stack && target != MediaTarget::List && is_animated_image(&bytes) {
            media.animation = Some(Arc::new(AnimationSource {
                database: database.to_owned(),
                item: item.clone(),
                source: AnimationData::File(path),
            }));
        }
        if let Some((image, pixels)) = decode(bytes, edge) {
            media.thumbnail = Some(image);
            media.pixels = Some(pixels);
        }
    } else if item.kind == "richText" {
        let mut statement = tx
            .prepare(
                "SELECT type, data FROM representation WHERE itemRowID=?1 AND type IN ('public.rtf','com.apple.flat-rtfd','public.html') AND (SELECT COUNT(DISTINCT itemIndex) FROM representation WHERE itemRowID=?1 AND type IN ('public.utf8-plain-text','public.utf16-plain-text','public.utf16-external-plain-text','public.plain-text','public.url','public.rtf','com.apple.flat-rtfd','public.html'))=1 ORDER BY CASE type WHEN 'public.rtf' THEN 0 WHEN 'com.apple.flat-rtfd' THEN 1 ELSE 2 END, itemIndex, position",
            )
            .ok()?;
        let rows = statement
            .query_map([item.row_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
            })
            .ok()?;
        let mut rtf: Option<Vec<u8>> = None;
        let mut html: Option<Vec<u8>> = None;
        for row in rows.flatten() {
            match row.0.as_str() {
                "public.html" => {
                    if html.is_none() {
                        html = Some(row.1);
                    }
                }
                _ => {
                    if rtf.is_none() {
                        rtf = Some(row.1);
                    }
                }
            }
        }
        let limit = if target == MediaTarget::Preview {
            20_000
        } else {
            2_000
        };
        if let Some(rich) = rich_text(rtf.as_deref(), html.as_deref(), limit) {
            media.rich = Some(rich);
        } else if let Some(data) = rtf.as_deref() {
            // Some sources store plain text under the RTF type; show it verbatim
            // rather than dropping the card content.
            let text = String::from_utf8_lossy(data);
            if !text.trim_start().starts_with("{\\rtf") && !text.trim().is_empty() {
                media.rich = Some(RichText {
                    text: truncate_chars(text.trim(), limit),
                    styles: Vec::new(),
                });
            }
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
        let animation = if target == MediaTarget::List || item.is_preview_only {
            None
        } else if is_animated_image(&bytes) {
            Some(animation_data)
        } else if let AnimationData::Representation {
            item_index,
            position,
        } = animation_data
        {
            // Browsers can put a still TIFF or PNG before the animated format of the same image.
            let mut formats = tx.prepare(
                "SELECT position, data FROM representation WHERE itemRowID=? AND itemIndex=? AND position<>?
                 AND type IN ('com.compuserve.gif','org.webmproject.webp','public.webp','public.png','public.image')
                 ORDER BY position",
            ).ok()?;
            let mut rows = formats.query([item.row_id, item_index, position]).ok()?;
            let mut alternate = None;
            while let Some(row) = rows.next().ok()? {
                if is_animated_image(row.get_ref(1).ok()?.as_blob().ok()?) {
                    alternate = Some(AnimationData::Representation {
                        item_index,
                        position: row.get(0).ok()?,
                    });
                    break;
                }
            }
            alternate
        } else {
            None
        };
        if let Some(source) = animation {
            media.animation = Some(Arc::new(AnimationSource {
                database: database.to_owned(),
                item: item.clone(),
                source,
            }));
        }
        if let Some((image, pixels)) = decode(bytes, edge) {
            media.thumbnail = Some(image);
            media.pixels = Some(pixels);
        }
    }
    Some(())
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct RunStyle {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

fn run_highlight(style: RunStyle) -> HighlightStyle {
    HighlightStyle {
        font_weight: style.bold.then_some(FontWeight::SEMIBOLD),
        font_style: style.italic.then_some(FontStyle::Italic),
        underline: style.underline.then_some(UnderlineStyle {
            thickness: px(1.),
            color: None,
            wavy: false,
        }),
        strikethrough: style.strike.then_some(StrikethroughStyle {
            thickness: px(1.),
            color: None,
        }),
        ..Default::default()
    }
}

fn truncate_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

fn rich_text(rtf: Option<&[u8]>, html: Option<&[u8]>, limit: usize) -> Option<RichText> {
    if let Some(data) = rtf
        && let Some(rich) = rtf_rich_text(data, limit)
    {
        return Some(rich);
    }
    html.and_then(|data| html_rich_text(data, limit))
}

fn build_rich(chars: Vec<(char, RunStyle)>, limit: usize) -> Option<RichText> {
    let start = chars.iter().position(|(ch, _)| !ch.is_whitespace())?;
    let end = chars.iter().rposition(|(ch, _)| !ch.is_whitespace())? + 1;
    let mut text = String::new();
    let mut styles = Vec::new();
    let mut run_start = 0usize;
    let mut run_style = chars[start].1;
    for (ch, style) in chars[start..end].iter().take(limit) {
        if *style != run_style {
            push_run(&mut styles, run_start..text.len(), run_style);
            run_start = text.len();
            run_style = *style;
        }
        text.push(*ch);
    }
    push_run(&mut styles, run_start..text.len(), run_style);
    Some(RichText { text, styles })
}

fn push_run(
    styles: &mut Vec<(Range<usize>, HighlightStyle)>,
    range: Range<usize>,
    style: RunStyle,
) {
    if range.is_empty() || style == RunStyle::default() {
        return;
    }
    styles.push((range, run_highlight(style)));
}

const RTF_SKIP_DESTINATIONS: &[&str] = &[
    "fonttbl",
    "colortbl",
    "stylesheet",
    "info",
    "pict",
    "object",
    "header",
    "headerl",
    "headerr",
    "headerf",
    "footer",
    "footerl",
    "footerr",
    "footerf",
    "footnote",
    "annotation",
    "listtable",
    "listoverridetable",
    "rsidtbl",
    "generator",
    "xmlnstbl",
    "themedata",
    "colorschememapping",
    "latentstyles",
    "datastore",
    "fldinst",
    "filetbl",
    "revtbl",
    "pgdsctbl",
    "bkmkstart",
    "bkmkend",
    "shppict",
    "nonshppict",
    "pntext",
    "pntxta",
    "pntxtb",
];

fn cp1252(byte: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    if (0x80..0xA0).contains(&byte) {
        HIGH[(byte - 0x80) as usize]
    } else {
        byte as char
    }
}

fn utf8_width(byte: u8) -> usize {
    match byte {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => 1,
    }
}

struct RtfParser<'a> {
    data: &'a [u8],
    pos: usize,
    out: Vec<(char, RunStyle)>,
    style: RunStyle,
    skip: bool,
    uc: usize,
    skip_chars: usize,
    stack: Vec<(RunStyle, bool, usize)>,
    cap: usize,
}

fn rtf_rich_text(data: &[u8], limit: usize) -> Option<RichText> {
    let data = data.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(data);
    if !data.starts_with(b"{\\rtf") {
        return None;
    }
    let mut parser = RtfParser {
        data,
        pos: 0,
        out: Vec::new(),
        style: RunStyle::default(),
        skip: false,
        uc: 1,
        skip_chars: 0,
        stack: Vec::new(),
        cap: limit.saturating_add(8_192),
    };
    parser.run();
    build_rich(parser.out, limit)
}

impl RtfParser<'_> {
    fn run(&mut self) {
        while self.pos < self.data.len() && self.out.len() < self.cap {
            let byte = self.data[self.pos];
            match byte {
                b'{' => {
                    self.stack.push((self.style, self.skip, self.uc));
                    self.pos += 1;
                }
                b'}' => {
                    if let Some((style, skip, uc)) = self.stack.pop() {
                        self.style = style;
                        self.skip = skip;
                        self.uc = uc;
                    }
                    self.pos += 1;
                }
                b'\\' => self.control(),
                b'\r' | b'\n' => self.pos += 1,
                _ if byte < 0x80 => {
                    self.pos += 1;
                    self.push(byte as char);
                }
                _ => {
                    let width = utf8_width(byte);
                    if width > 1
                        && self.pos + width <= self.data.len()
                        && let Ok(value) =
                            std::str::from_utf8(&self.data[self.pos..self.pos + width])
                        && let Some(ch) = value.chars().next()
                    {
                        self.pos += width;
                        self.push(ch);
                        continue;
                    }
                    self.pos += 1;
                    self.push(cp1252(byte));
                }
            }
        }
    }

    fn push(&mut self, ch: char) {
        if self.skip {
            return;
        }
        if self.skip_chars > 0 {
            self.skip_chars -= 1;
            return;
        }
        if self.out.len() < self.cap {
            self.out.push((ch, self.style));
        }
    }

    fn control(&mut self) {
        self.pos += 1;
        if self.pos >= self.data.len() {
            return;
        }
        let byte = self.data[self.pos];
        if byte == b'*' {
            self.skip = true;
            self.pos += 1;
            return;
        }
        if !byte.is_ascii_alphabetic() {
            self.pos += 1;
            match byte {
                b'\\' | b'{' | b'}' => self.push(byte as char),
                b'~' => self.push('\u{a0}'),
                b'_' => self.push('-'),
                b'\'' => {
                    let start = self.pos;
                    let end = (start + 2).min(self.data.len());
                    let hex = std::str::from_utf8(&self.data[start..end])
                        .ok()
                        .and_then(|value| u8::from_str_radix(value, 16).ok());
                    self.pos = end;
                    if let Some(value) = hex {
                        self.push(cp1252(value));
                    }
                }
                _ => {}
            }
            return;
        }
        let start = self.pos;
        while self.pos < self.data.len() && self.data[self.pos].is_ascii_alphabetic() {
            self.pos += 1;
        }
        let word = std::str::from_utf8(&self.data[start..self.pos]).unwrap_or("");
        let mut negative = false;
        if self.pos < self.data.len() && self.data[self.pos] == b'-' {
            negative = true;
            self.pos += 1;
        }
        let param_start = self.pos;
        while self.pos < self.data.len() && self.data[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        let has_param = self.pos > param_start || negative;
        let param = if self.pos > param_start {
            let value: i32 = std::str::from_utf8(&self.data[param_start..self.pos])
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            if negative { -value } else { value }
        } else if negative {
            -1
        } else {
            0
        };
        if self.pos < self.data.len() && self.data[self.pos] == b' ' {
            self.pos += 1;
        }
        match word {
            "par" | "line" | "page" | "sect" => self.push('\n'),
            "tab" => self.push('\t'),
            "b" => self.style.bold = !has_param || param != 0,
            "i" => self.style.italic = !has_param || param != 0,
            "ul" => self.style.underline = !has_param || param != 0,
            "ulnone" => self.style.underline = false,
            "strike" => self.style.strike = !has_param || param != 0,
            "plain" => self.style = RunStyle::default(),
            "uc" => self.uc = param.max(0) as usize,
            "u" if has_param => {
                let code = if param < 0 { param + 65_536 } else { param };
                if let Some(ch) = char::from_u32(code as u32) {
                    self.push(ch);
                }
                self.skip_chars = self.uc;
            }
            word if RTF_SKIP_DESTINATIONS.contains(&word) => self.skip = true,
            _ => {}
        }
    }
}

fn decode_entity(entity: &str) -> Option<char> {
    match entity {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{a0}'),
        "mdash" => Some('—'),
        "ndash" => Some('–'),
        "hellip" => Some('…'),
        "copy" => Some('©'),
        "reg" => Some('®'),
        "trade" => Some('™'),
        "lsquo" => Some('‘'),
        "rsquo" => Some('’'),
        "ldquo" => Some('“'),
        "rdquo" => Some('”'),
        "bull" => Some('•'),
        _ => {
            let numeric = entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| {
                    entity
                        .strip_prefix('#')
                        .and_then(|digits| digits.parse::<u32>().ok())
                });
            numeric.and_then(char::from_u32)
        }
    }
}

fn html_rich_text(data: &[u8], limit: usize) -> Option<RichText> {
    let html = String::from_utf8_lossy(data);
    let bytes = html.as_bytes();
    let mut out: Vec<(char, RunStyle)> = Vec::new();
    let mut style = RunStyle::default();
    let mut stack: Vec<(String, RunStyle)> = Vec::new();
    let mut skipping = 0usize;
    let mut pos = 0usize;
    let cap = limit.saturating_add(8_192);
    while pos < bytes.len() && out.len() < cap {
        let byte = bytes[pos];
        if byte == b'<' {
            let Some(close) = html[pos + 1..].find('>') else {
                break;
            };
            let tag = &html[pos + 1..pos + 1 + close];
            pos += close + 2;
            let trimmed = tag.trim();
            let closing = trimmed.starts_with('/');
            let name: String = trimmed
                .trim_start_matches('/')
                .chars()
                .take_while(|ch| ch.is_ascii_alphanumeric())
                .collect::<String>()
                .to_ascii_lowercase();
            if skipping > 0 {
                if closing && matches!(name.as_str(), "script" | "style" | "head" | "title") {
                    skipping -= 1;
                }
                continue;
            }
            match name.as_str() {
                "script" | "style" | "head" | "title" if !closing => skipping += 1,
                "br" => {
                    out.push(('\n', style));
                }
                "p" | "div" | "li" | "tr" | "blockquote" | "pre" | "h1" | "h2" | "h3" | "h4"
                | "h5" | "h6" => {
                    if (closing || name == "li") && out.last().is_some_and(|(ch, _)| *ch != '\n') {
                        out.push(('\n', style));
                    }
                }
                "b" | "strong" | "i" | "em" | "u" | "ins" | "s" | "strike" | "del" => {
                    if closing {
                        if let Some(index) = stack.iter().rposition(|(tag, _)| *tag == name) {
                            style = stack[index].1;
                            stack.truncate(index);
                        }
                    } else {
                        stack.push((name.clone(), style));
                        match name.as_str() {
                            "b" | "strong" => style.bold = true,
                            "i" | "em" => style.italic = true,
                            "u" | "ins" => style.underline = true,
                            _ => style.strike = true,
                        }
                    }
                }
                _ => {}
            }
        } else if byte == b'&' {
            let end = (pos + 12).min(bytes.len());
            let mut terminator = None;
            for (offset, &candidate) in bytes[pos + 1..end].iter().enumerate() {
                if candidate == b';' {
                    terminator = Some(pos + 1 + offset);
                    break;
                }
                if matches!(candidate, b'<' | b'&' | b' ') {
                    break;
                }
            }
            if skipping > 0 {
                pos = terminator.map_or(pos + 1, |end| end + 1);
                continue;
            }
            if let Some(end) = terminator
                && let Some(ch) = decode_entity(&html[pos + 1..end])
            {
                pos = end + 1;
                if ch == '\u{a0}' {
                    out.push((ch, style));
                } else if ch.is_whitespace() {
                    if out
                        .last()
                        .is_some_and(|(last, _)| !matches!(last, '\n' | ' '))
                    {
                        out.push((' ', style));
                    }
                } else {
                    out.push((ch, style));
                }
                continue;
            }
            pos += 1;
            if !out
                .last()
                .is_some_and(|(last, _)| matches!(last, '\n' | ' '))
            {
                out.push(('&', style));
            }
        } else {
            let Some(ch) = html[pos..].chars().next() else {
                break;
            };
            pos += ch.len_utf8();
            if skipping > 0 {
                continue;
            }
            if ch == '\u{a0}' {
                out.push((ch, style));
            } else if ch.is_whitespace() {
                if out
                    .last()
                    .is_some_and(|(last, _)| !matches!(last, '\n' | ' '))
                {
                    out.push((' ', style));
                }
            } else {
                out.push((ch, style));
            }
        }
    }
    build_rich(out, limit)
}

fn is_animated_image(data: &[u8]) -> bool {
    match image::guess_format(data).ok() {
        Some(ImageFormat::Gif) => gif_is_animated(data),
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

/// Walks the GIF block structure without decoding pixels and reports whether a
/// second image descriptor is present.
fn gif_is_animated(data: &[u8]) -> bool {
    if data.len() < 13 || !(data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")) {
        return false;
    }
    let packed = data[10];
    let mut offset = 13usize;
    if packed & 0x80 != 0 {
        offset = offset.saturating_add(3 * (1usize << ((packed & 0x07) + 1)));
    }
    let skip_sub_blocks = |offset: &mut usize| -> bool {
        loop {
            let Some(&length) = data.get(*offset) else {
                return false;
            };
            *offset += 1;
            if length == 0 {
                return true;
            }
            let next = *offset + length as usize;
            if next > data.len() {
                return false;
            }
            *offset = next;
        }
    };
    let mut frames = 0usize;
    while offset < data.len() {
        match data[offset] {
            0x3B => break,
            0x21 => {
                offset += 2;
                if !skip_sub_blocks(&mut offset) {
                    break;
                }
            }
            0x2C => {
                if offset + 10 > data.len() {
                    break;
                }
                let image_packed = data[offset + 9];
                offset += 10;
                if image_packed & 0x80 != 0 {
                    offset = offset.saturating_add(3 * (1usize << ((image_packed & 0x07) + 1)));
                }
                offset += 1;
                if offset > data.len() || !skip_sub_blocks(&mut offset) {
                    break;
                }
                frames += 1;
                if frames >= 2 {
                    return true;
                }
            }
            _ => break,
        }
    }
    false
}

pub(super) fn decode(data: Vec<u8>, edge: usize) -> Option<(Arc<RenderImage>, (usize, usize))> {
    #[cfg(windows)]
    if edge <= ANIMATION_EDGE
        && let Some(thumbnail) = wdrop_platform::image_thumbnail(&data, edge as u32)
    {
        return Some(thumbnail);
    }
    let image = image::load_from_memory(&data).ok()?;
    let original = (image.width() as usize, image.height() as usize);
    let mut buffer = if original.0.max(original.1) > edge {
        image.thumbnail(edge as u32, edge as u32).into_rgba8()
    } else {
        image.into_rgba8()
    };
    for pixel in buffer.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let render = RenderImage::new(vec![Frame::new(buffer)]);
    Some((Arc::new(render), original))
}

#[cfg(test)]
mod tests {
    use super::{load, start_animation};
    use gpui::{FontStyle, FontWeight, HighlightStyle};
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

    fn single_frame_gif() -> Vec<u8> {
        let mut bytes = Vec::new();
        let frame = Frame::from_parts(
            RgbaImage::from_pixel(16, 8, Rgba([10, 20, 30, 255])),
            0,
            0,
            Delay::from_numer_denom_ms(100, 1),
        );
        GifEncoder::new(&mut bytes).encode_frames([frame]).unwrap();
        bytes
    }

    #[test]
    fn single_frame_gif_is_not_treated_as_animated() {
        assert!(super::is_animated_image(&gif()));
        assert!(!super::is_animated_image(&single_frame_gif()));
        assert!(!super::is_animated_image(b"not an image"));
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

    fn assert_sorted(rich: &super::RichText) {
        let mut end = 0;
        for (range, _) in &rich.styles {
            assert!(
                range.start >= end,
                "runs must be ascending and non-overlapping"
            );
            assert!(range.start < range.end, "runs must not be empty");
            assert!(rich.text.is_char_boundary(range.start));
            assert!(rich.text.is_char_boundary(range.end));
            end = range.end;
        }
    }

    #[test]
    fn rtf_rich_text_parses_bold_italic_underline_and_unicode() {
        let rtf = br"{\rtf1\ansi{\fonttbl{\f0 Helvetica;}}\f0\b Bold\b0  plain \i italic\i0  \ul under\ulnone  \u26085?\par second line}";
        let rich = super::rich_text(Some(rtf), None, 2_000).expect("rtf parses");
        assert_eq!(rich.text, "Bold plain italic under 日\nsecond line");
        assert_sorted(&rich);
        let styled: Vec<(&str, HighlightStyle)> = rich
            .styles
            .iter()
            .map(|(range, style)| (&rich.text[range.clone()], *style))
            .collect();
        let bold = styled.iter().find(|(text, _)| *text == "Bold").unwrap();
        assert_eq!(bold.1.font_weight, Some(FontWeight::SEMIBOLD));
        let italic = styled.iter().find(|(text, _)| *text == "italic").unwrap();
        assert_eq!(italic.1.font_style, Some(FontStyle::Italic));
        let underline = styled.iter().find(|(text, _)| *text == "under").unwrap();
        assert!(underline.1.underline.is_some());
        assert!(styled.iter().all(|(text, _)| *text != "plain"));
    }

    #[test]
    fn html_rich_text_keeps_emphasis_and_drops_markup() {
        let html = br"<p>Hello <b>bold</b> and <i>italic</i> &amp; <u>under</u> <s>gone</s></p><script>bad()</script>";
        let rich = super::rich_text(None, Some(html), 2_000).expect("html parses");
        assert_eq!(rich.text, "Hello bold and italic & under gone");
        assert_sorted(&rich);
        let style_of = |needle: &str| {
            rich.styles
                .iter()
                .find(|(range, _)| &rich.text[range.clone()] == needle)
                .map(|(_, style)| *style)
                .unwrap_or_else(|| {
                    panic!(
                        "missing {needle:?} in {:?}",
                        rich.styles
                            .iter()
                            .map(|(range, _)| &rich.text[range.clone()])
                            .collect::<Vec<_>>()
                    )
                })
        };
        assert_eq!(style_of("bold").font_weight, Some(FontWeight::SEMIBOLD));
        assert_eq!(style_of("italic").font_style, Some(FontStyle::Italic));
        assert!(style_of("under").underline.is_some());
        assert!(style_of("gone").strikethrough.is_some());
    }

    #[test]
    fn rich_text_limits_output_and_rejects_non_rich_data() {
        let rtf = br"{\rtf1\ansi\b bold}";
        let rich = super::rich_text(Some(rtf), None, 2).unwrap();
        assert_eq!(rich.text, "bo");
        assert_sorted(&rich);
        assert!(super::rich_text(Some(b"not rtf"), None, 2_000).is_none());
        assert!(super::rich_text(Some(br"{\rtf1}"), None, 2_000).is_none());
    }
}
