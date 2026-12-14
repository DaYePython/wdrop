use crate::pending::prepare::{color_hex, fallback_text, preview_png};
use crate::writer::{Capture, timestamp};
use crate::{DatabaseReader, PersistenceError};
use rusqlite::{Connection, params};
use std::borrow::Cow;
use unicode_segmentation::UnicodeSegmentation;
use wdrop_domain::{Zone, contains_sensitive_content, representation_fingerprint};

const UTF8: &str = "public.utf8-plain-text";

/// A single NSPasteboardItem format in pasteboard order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Representation {
    pub item_index: usize,
    pub type_id: String,
    pub data: Vec<u8>,
}

impl Representation {
    pub fn is_image(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            use objc2_foundation::NSString;
            use objc2_uniform_type_identifiers::{UTType, UTTypeImage};
            // SAFETY: UTTypeImage is available on all supported macOS versions.
            UTType::typeWithIdentifier(&NSString::from_str(&self.type_id))
                .is_some_and(|ty| ty.conformsToType(unsafe { UTTypeImage }))
        }
        #[cfg(not(target_os = "macos"))]
        {
            matches!(
                self.type_id.as_str(),
                "public.png"
                    | "public.tiff"
                    | "public.jpeg"
                    | "public.heic"
                    | "com.compuserve.gif"
                    | "org.webmproject.webp"
                    | "public.svg-image"
                    | "com.microsoft.bmp"
            )
        }
    }

    fn is_rich_text(&self) -> bool {
        matches!(
            self.type_id.as_str(),
            "public.rtf" | "public.html" | "com.apple.flat-rtfd"
        )
    }

    pub fn plain_text(text: &str) -> Self {
        Self {
            item_index: 0,
            type_id: UTF8.into(),
            data: text.as_bytes().to_vec(),
        }
    }
}

pub(crate) struct Entry<'a> {
    pub hash: String,
    pub sensitive: bool,
    pub(crate) kind: String,
    pub(crate) title: String,
    pub(crate) search: String,
    pub(crate) preview_only: bool,
    pub(crate) formats: Vec<Cow<'a, Representation>>,
}

impl<'a> Entry<'a> {
    pub fn new(formats: &'a [Representation]) -> Option<Self> {
        Self::prepare(formats.iter().map(Cow::Borrowed).collect(), usize::MAX)
    }

    pub(crate) fn prepare(
        mut formats: Vec<Cow<'a, Representation>>,
        maximum: usize,
    ) -> Option<Self> {
        formats.sort_by_key(|format| format.item_index);
        complete_text(&mut formats, maximum);
        let text = formats
            .iter()
            .find(|format| format.type_id == UTF8)
            .map(|format| String::from_utf8_lossy(&format.data))
            .unwrap_or_default();
        let text = text.trim();
        let color = if matches!(text.len(), 4 | 7)
            && text.starts_with('#')
            && text[1..].bytes().all(|b| b.is_ascii_hexdigit())
        {
            Some(text.to_ascii_uppercase())
        } else {
            formats
                .iter()
                .find(|f| f.type_id == "com.apple.cocoa.pasteboard.color")
                .and_then(|f| color_hex(&f.data))
        };
        let kind = if color.is_some() {
            "color"
        } else if text.is_empty() {
            if !formats.iter().any(|f| f.is_image()) {
                return None;
            }
            "image"
        } else if is_web_url(text) {
            "link"
        } else if formats.iter().any(|f| f.is_rich_text()) {
            "richText"
        } else {
            "text"
        };
        let search =
            color.unwrap_or_else(|| text.graphemes(true).take(100_000).collect::<String>());
        let title = search
            .split([
                '\r', '\n', '\u{B}', '\u{C}', '\u{85}', '\u{2028}', '\u{2029}',
            ])
            .next()
            .unwrap_or_default()
            .trim()
            .graphemes(true)
            .take(200)
            .collect();
        let sensitive =
            matches!(kind, "text" | "richText" | "link") && contains_sensitive_content(&search);
        let preview_only = fit(&mut formats, maximum, kind);
        if formats.is_empty() {
            return None;
        }
        Some(Self::from_snapshot(
            formats,
            kind.into(),
            title,
            search,
            sensitive,
            preview_only,
        ))
    }

    /// Swift classifies the original copy before it limits the stored representations.
    pub(crate) fn from_snapshot(
        formats: Vec<Cow<'a, Representation>>,
        kind: String,
        title: String,
        search: String,
        sensitive: bool,
        preview_only: bool,
    ) -> Self {
        let hash = representation_fingerprint(
            &formats
                .iter()
                .map(|f| (f.item_index, f.type_id.as_str(), f.data.as_slice()))
                .collect::<Vec<_>>(),
        );
        Self {
            hash,
            sensitive,
            kind,
            title,
            search,
            preview_only,
            formats,
        }
    }

    pub fn insert(
        &self,
        db: &Connection,
        zone: Zone,
        capture: Capture<'_>,
    ) -> Result<i64, PersistenceError> {
        db.execute(
            "INSERT INTO item (id, zone, storage, kind, title, searchText, sourceApp, sourceAppName,
             isSensitive, contentHash, isPreviewOnly, createdAt, lastUsedAt, useCount, syncVersion)
             VALUES (?1,?2,'copy',?3,?4,?5,?6,?7,?8,?9,?10,?11,?11,0,0)",
            params![capture.id.as_bytes(), zone.as_db_value(), self.kind, self.title, self.search, capture.source_app, capture.source_app_name, self.sensitive, self.hash, self.preview_only, timestamp(capture.at)],
        )?;
        let id = db.last_insert_rowid();
        let mut insert = db.prepare_cached("INSERT INTO representation (itemRowID, itemIndex, position, type, data) VALUES (?, ?, ?, ?, ?)")?;
        let mut index = None;
        let mut position = 0;
        for format in &self.formats {
            if index != Some(format.item_index) {
                index = Some(format.item_index);
                position = 0;
            }
            let item_index =
                i64::try_from(format.item_index).map_err(|_| PersistenceError::ItemUnavailable)?;
            insert.execute(params![
                id,
                item_index,
                position,
                format.type_id,
                format.data
            ])?;
            position += 1;
        }
        Ok(id)
    }
}

// ClipboardMonitor passes the first text that did not fit alongside the full
// formats. Swift regenerates that UTF-8 source at the end of its item, omitting
// whitespace-only backups. Do this before assigning space to synthesized text.
fn complete_text(formats: &mut Vec<Cow<'_, Representation>>, maximum: usize) {
    let mut remaining = maximum;
    let mut oversized = None;
    for format in formats.extract_if(.., |format| {
        if format.type_id != UTF8 {
            return false;
        }
        if format.data.len() > remaining {
            return true;
        }
        remaining -= format.data.len();
        false
    }) {
        oversized.get_or_insert(format);
    }
    if let Some(mut format) = oversized {
        let text = String::from_utf8_lossy(&format.data);
        if !text.trim().is_empty() {
            if let Cow::Owned(text) = text {
                format.to_mut().data = text.into_bytes();
            }
            formats.push(format);
            formats.sort_by_key(|f| f.item_index);
        }
    }
    // Derive a missing UTF-8 representation independently for each item.
    let mut generated = Vec::new();
    for item in formats.chunk_by(|a, b| a.item_index == b.item_index) {
        if !item.iter().any(|format| format.type_id == UTF8)
            && let Some(text) = fallback_text(item)
            && !text.trim().is_empty()
        {
            generated.push(Cow::Owned(Representation {
                item_index: item[0].item_index,
                type_id: UTF8.into(),
                data: text.into_bytes(),
            }));
        }
    }
    if !generated.is_empty() {
        formats.extend(generated);
        formats.sort_by_key(|format| format.item_index);
    }
}

/// Reserve space for UTF-8 first, including synthesized text. Both passes
/// retain the original order. Return whether the saved copy is preview-only.
fn fit(formats: &mut Vec<Cow<'_, Representation>>, maximum: usize, kind: &str) -> bool {
    if maximum == usize::MAX {
        return false;
    }
    let mut remaining = maximum;
    let mut truncated = false;
    formats.retain_mut(|format| {
        if format.type_id != UTF8 {
            return true;
        }
        if format.data.len() > remaining {
            truncated = true;
            let text = String::from_utf8_lossy(&format.data);
            let mut end = remaining;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            if end == 0 {
                return false;
            }
            let prefix = text.as_bytes()[..end].to_vec();
            format.to_mut().data = prefix;
        }
        remaining -= format.data.len();
        true
    });

    let mut oversized_image = None;
    let mut keeps_image = false;
    formats.retain_mut(|format| {
        if format.type_id == UTF8 {
            return true;
        }
        let fits = format.data.len() <= remaining;
        if fits {
            remaining -= format.data.len();
        }
        if kind == "image" && !keeps_image && format.is_image() {
            if fits {
                keeps_image = true;
                oversized_image = None;
            } else if oversized_image.is_none() {
                oversized_image = Some(std::mem::take(&mut format.to_mut().data));
            }
        }
        fits
    });
    if let Some(data) = oversized_image.and_then(|bytes| preview_png(&bytes, remaining)) {
        formats.push(Cow::Owned(Representation {
            item_index: 0,
            type_id: "public.png".into(),
            data,
        }));
    }
    truncated
        || (kind == "image" && !keeps_image)
        || (kind == "richText" && !formats.iter().any(|f| f.is_rich_text()))
}

fn is_web_url(text: &str) -> bool {
    let Some((scheme, _)) = text.split_once("://") else {
        return false;
    };
    (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        && !text.contains(char::is_whitespace)
        && url::Url::parse(text).is_ok_and(|url| url.has_host())
}

impl DatabaseReader {
    pub fn representations(&self, row_id: i64) -> Result<Vec<Representation>, PersistenceError> {
        let mut stmt = self.connection.prepare_cached(
            "SELECT itemIndex, type, data FROM representation
             WHERE itemRowID = ? ORDER BY itemIndex, position",
        )?;
        Ok(stmt
            .query_map([row_id], |row| {
                let index: i64 = row.get(0)?;
                Ok(Representation {
                    item_index: usize::try_from(index)
                        .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, index))?,
                    type_id: row.get(1)?,
                    data: row.get(2)?,
                })
            })?
            .collect::<Result<_, _>>()?)
    }
}
