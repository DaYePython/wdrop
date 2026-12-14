use crate::writer::{Capture, timestamp};
use crate::{DatabaseReader, PersistenceError};
use rusqlite::{Connection, params};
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
    pub(crate) kind: &'static str,
    pub(crate) title: String,
    pub(crate) search: String,
    preview_only: bool,
    formats: Vec<&'a Representation>,
}

impl<'a> Entry<'a> {
    pub fn new(formats: &'a [Representation]) -> Option<Self> {
        let mut formats: Vec<_> = formats.iter().collect();
        formats.sort_by_key(|format| format.item_index);
        let text = [UTF8, "public.plain-text", "public.url"]
            .iter()
            .find_map(|kind| {
                formats
                    .iter()
                    .find(|f| f.type_id == *kind)
                    .and_then(|format| {
                        let text = std::str::from_utf8(&format.data).ok()?.trim();
                        (!text.is_empty()).then_some(text)
                    })
            })
            .unwrap_or_default();
        let kind = if matches!(text.len(), 4 | 7)
            && text.starts_with('#')
            && text[1..].bytes().all(|b| b.is_ascii_hexdigit())
        {
            "color"
        } else if text.is_empty() {
            if !formats.iter().any(|f| {
                matches!(
                    f.type_id.as_str(),
                    "public.png"
                        | "public.tiff"
                        | "public.jpeg"
                        | "public.heic"
                        | "com.compuserve.gif"
                        | "org.webmproject.webp"
                )
            }) {
                return None;
            }
            "image"
        } else if is_web_url(text) {
            "link"
        } else if formats.iter().any(|f| {
            matches!(
                f.type_id.as_str(),
                "public.rtf" | "public.html" | "com.apple.flat-rtfd"
            )
        }) {
            "richText"
        } else {
            "text"
        };
        let search = if kind == "color" {
            text.to_ascii_uppercase()
        } else {
            text.graphemes(true).take(100_000).collect::<String>()
        };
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
        Some(Self::from_snapshot(
            formats, kind, title, search, sensitive, false,
        ))
    }

    /// Swift classifies the original copy before it limits the stored representations.
    pub(crate) fn from_snapshot(
        formats: Vec<&'a Representation>,
        kind: &'static str,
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
