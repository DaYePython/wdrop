use crate::{
    DatabaseReader, DatabaseWriter, ItemSummary, PersistenceError, content, files::refresh_stack,
    writer::timestamp,
};
use chrono::Utc;
use rusqlite::{OptionalExtension, params};
use std::{
    fs,
    path::{Path, PathBuf},
};
use unicode_segmentation::UnicodeSegmentation;
use uuid::Uuid;

pub const DEFAULT_EXCERPT_LIMIT: usize = 4_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingExtractionItem {
    pub row_id: i64,
    pub id: Uuid,
    pub storage: String,
    pub title: String,
    pub bookmark: Option<Vec<u8>>,
    pub last_known_path: Option<String>,
    pub blob_hash: Option<String>,
    pub health: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingLinkItem {
    pub id: Uuid,
    pub title: String,
    pub url_text: String,
    pub is_renamed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingOcrImage {
    pub id: Uuid,
    pub storage: String,
    pub bookmark: Option<Vec<u8>>,
    pub last_known_path: Option<String>,
    pub blob_hash: Option<String>,
    pub content_hash: Option<String>,
    pub health: Option<String>,
}

/// Offline, platform-agnostic local text recognizer trait (no cloud fallback).
pub trait LocalTextRecognizer: Send + Sync {
    fn is_available(&self) -> bool {
        false
    }
    fn recognize(&self, _image_path: &Path, _image_bytes: Option<&[u8]>) -> Option<String> {
        None
    }
}

pub struct UnavailableTextRecognizer;
impl LocalTextRecognizer for UnavailableTextRecognizer {}

impl DatabaseReader {
    /// Local-only text for the selected file or image. Keep OCR out of the
    /// clipboard payload, classification excerpt and scrolling card summaries.
    pub fn extracted_preview(
        &self,
        item: &ItemSummary,
    ) -> Result<Option<String>, PersistenceError> {
        if item.is_sensitive || item.is_stack {
            return Ok(None);
        }
        let text = if item.kind == "image" {
            if !self.query_schema.has_item_column("recognizedText") {
                return Ok(None);
            }
            let recognized = match (self.query_schema.has_item_column("id"), item.id) {
                (true, Some(id)) => self
                    .connection
                    .query_row(
                        "SELECT recognizedText FROM item WHERE rowID=? AND id=? AND isSensitive=0 AND kind='image'",
                        params![item.row_id, id.as_bytes()],
                        |row| row.get::<_, Option<String>>(0),
                    )
                    .optional()?,
                (has_id_column, None) => {
                    let id_filter = if has_id_column {
                        " AND id IS NULL"
                    } else {
                        ""
                    };
                    let query = format!(
                        "SELECT recognizedText FROM item WHERE rowID=? AND zone=? AND title=?
                         AND isSensitive=0 AND kind='image' AND CAST(createdAt AS TEXT)=?
                         AND substr(searchText, 1, 1001)=?{id_filter}"
                    );
                    self.connection
                        .query_row(
                            &query,
                            params![
                                item.row_id,
                                item.zone.as_db_value(),
                                item.title,
                                item.created_at,
                                item.search_text,
                            ],
                            |row| row.get::<_, Option<String>>(0),
                        )
                        .optional()?
                }
                (false, Some(_)) => return Err(PersistenceError::ItemUnavailable),
            };
            recognized.ok_or(PersistenceError::ItemUnavailable)?
        } else if item.is_file {
            // Swift stores the original path on the first line of searchText.
            self.item_preview(item)?
                .split_once('\n')
                .map(|(_, body)| body.to_owned())
        } else {
            None
        };
        Ok(text.filter(|s| !s.is_empty()))
    }
}

impl DatabaseWriter {
    pub fn items_needing_extraction(
        &self,
        limit: usize,
    ) -> Result<Vec<PendingExtractionItem>, PersistenceError> {
        let mut stmt = self.connection.prepare(
            "SELECT rowID, id, storage, title, bookmark, lastKnownPath, blobHash, health
             FROM item
             WHERE extractedAt IS NULL AND deletedAt IS NULL AND isStack = 0
               AND (blobHash IS NOT NULL OR bookmark IS NOT NULL OR storage = 'reference')
             ORDER BY createdAt DESC, rowID DESC LIMIT ?",
        )?;
        let rows = stmt.query_map([limit.max(1) as i64], |row| {
            Ok(PendingExtractionItem {
                row_id: row.get(0)?,
                id: Uuid::from_bytes(row.get(1)?),
                storage: row.get(2)?,
                title: row.get(3)?,
                bookmark: row.get(4)?,
                last_known_path: row.get(5)?,
                blob_hash: row.get(6)?,
                health: row.get(7)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn save_extraction(
        &self,
        snapshot: &PendingExtractionItem,
        extracted_text: Option<&str>,
    ) -> Result<bool, PersistenceError> {
        let tx = self.transaction()?;
        let current: Option<(
            Option<Vec<u8>>,
            Option<String>,
            Option<String>,
            String,
            Option<String>,
            String,
            Option<i64>,
        )> = tx
            .query_row(
                "SELECT bookmark, lastKnownPath, blobHash, title, health, searchText, parentRowID
                 FROM item WHERE id = ? AND extractedAt IS NULL AND deletedAt IS NULL",
                [snapshot.id.as_bytes()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .optional()?;
        let Some((bookmark, last_known, blob_hash, title, health, search_text, parent)) = current
        else {
            return Ok(false);
        };
        if bookmark != snapshot.bookmark
            || last_known != snapshot.last_known_path
            || blob_hash != snapshot.blob_hash
            || title != snapshot.title
            || health != snapshot.health
        {
            return Ok(false);
        }
        let path_line = search_text.split('\n').next().unwrap_or_default();
        let body = extracted_text.unwrap_or_default().trim();
        let updated_search = match (!path_line.is_empty(), !body.is_empty()) {
            (true, true) => format!("{path_line}\n{body}"),
            (true, false) => path_line.to_owned(),
            (false, true) => body.to_owned(),
            (false, false) => String::new(),
        };
        let now = timestamp(Utc::now());
        tx.execute(
            "UPDATE item SET searchText = ?, extractedAt = ? WHERE id = ?",
            params![updated_search, now, snapshot.id.as_bytes()],
        )?;
        if let Some(parent_row) = parent {
            refresh_stack(&tx, parent_row, true)?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Processes up to `batch_size` unextracted file items on disk and saves their text excerpts
    /// + `extractedAt`, unblocking full-text search and `ClassificationStore::PENDING`.
    pub fn process_extraction_batch(
        &self,
        batch_size: usize,
        limit: usize,
    ) -> Result<usize, PersistenceError> {
        let items = self.items_needing_extraction(batch_size)?;
        let mut processed = 0;
        for item in &items {
            let resolved_path = self.resolve_extraction_file(item);
            let excerpt = resolved_path.and_then(|path| {
                if item.storage == "reference" && is_cloud_placeholder_dataless(&path) {
                    return None;
                }
                let type_name = item.last_known_path.as_deref().unwrap_or(&item.title);
                extract_local_file_text(&path, type_name, limit)
            });
            if self.save_extraction(item, excerpt.as_deref())? {
                processed += 1;
            }
        }
        Ok(processed)
    }

    fn resolve_extraction_file(&self, item: &PendingExtractionItem) -> Option<PathBuf> {
        if let Some(hash) = &item.blob_hash {
            let blob = content::blob_path(&self.root, hash).ok()?;
            return blob.is_file().then_some(blob);
        }
        if item.storage == "reference" {
            let resolved = content::resolve_reference(
                item.bookmark.as_deref(),
                item.last_known_path.as_deref(),
            )
            .ok()?;
            return resolved.is_file().then_some(resolved);
        }
        None
    }

    fn link_since(since_seconds: f64) -> Option<String> {
        if !since_seconds.is_finite() || since_seconds <= 0.0 {
            return None;
        }
        let since = chrono::DateTime::<Utc>::from_timestamp_millis(
            (since_seconds * 1000.0).round() as i64,
        )?;
        Some(timestamp(since))
    }

    pub fn links_needing_metadata(
        &self,
        since_seconds: f64,
        ignored_apps: &[String],
        limit: usize,
    ) -> Result<Vec<PendingLinkItem>, PersistenceError> {
        let Some(since_str) = Self::link_since(since_seconds) else {
            return Ok(Vec::new());
        };
        let ignored_json = serde_json::to_string(ignored_apps).unwrap_or_else(|_| "[]".into());
        let mut stmt = self.connection.prepare(
            "SELECT id, title, searchText, isRenamed FROM item
             WHERE kind = 'link' AND linkFetchedAt IS NULL AND deletedAt IS NULL AND isSensitive = 0
               AND classificationRequest IS NOT 'external-opt-out'
               AND COALESCE(addedAt, createdAt) >= ?1
               AND NOT wdrop_app_excluded(sourceApp, ?2)
             ORDER BY createdAt DESC, rowID DESC LIMIT ?3",
        )?;
        let rows = stmt.query_map(
            params![
                since_str,
                ignored_json,
                i64::try_from(limit).unwrap_or(i64::MAX)
            ],
            |row| {
                Ok(PendingLinkItem {
                    id: Uuid::from_bytes(row.get(0)?),
                    title: row.get(1)?,
                    url_text: row.get(2)?,
                    is_renamed: row.get(3)?,
                })
            },
        )?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn link_still_eligible(
        &self,
        id: Uuid,
        expected_url: &str,
        since_seconds: f64,
        ignored_apps: &[String],
    ) -> Result<bool, PersistenceError> {
        let Some(since_str) = Self::link_since(since_seconds) else {
            return Ok(false);
        };
        let ignored_json = serde_json::to_string(ignored_apps).unwrap_or_else(|_| "[]".into());
        let current: Option<String> = self
            .connection
            .query_row(
                "SELECT searchText FROM item
                 WHERE id = ?1 AND kind = 'link' AND linkFetchedAt IS NULL
                   AND classificationRequest IS NOT 'external-opt-out'
                   AND deletedAt IS NULL AND isSensitive = 0
                   AND COALESCE(addedAt, createdAt) >= ?2
                   AND NOT wdrop_app_excluded(sourceApp, ?3)",
                params![id.as_bytes(), since_str, ignored_json],
                |row| row.get(0),
            )
            .optional()?;
        Ok(current.as_deref() == Some(expected_url))
    }

    pub fn save_link_metadata_if_eligible(
        &self,
        item: &PendingLinkItem,
        since_seconds: f64,
        ignored_apps: &[String],
        title: Option<&str>,
        icon: Option<(&str, &[u8])>,
    ) -> Result<bool, PersistenceError> {
        let tx = self.transaction()?;
        if !self.link_still_eligible(item.id, &item.url_text, since_seconds, ignored_apps)? {
            return Ok(false);
        }
        self.write_link_title(item.id, title)?;
        if let Some((host, data)) = icon
            && self.site_icon_needs_refresh(host).unwrap_or(true)
        {
            let _ = self.save_site_icon(host, data);
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn save_link_title(&self, id: Uuid, title: Option<&str>) -> Result<(), PersistenceError> {
        let tx = self.transaction()?;
        self.write_link_title(id, title)?;
        tx.commit()?;
        Ok(())
    }

    fn write_link_title(&self, id: Uuid, title: Option<&str>) -> Result<(), PersistenceError> {
        let row: Option<(String, String, bool)> = self.connection
            .query_row(
                "SELECT title, searchText, isRenamed FROM item
                 WHERE id = ? AND kind = 'link' AND linkFetchedAt IS NULL AND deletedAt IS NULL AND isSensitive = 0
                   AND classificationRequest IS NOT 'external-opt-out'",
                [id.as_bytes()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((current_title, search_text, is_renamed)) = row else {
            return Ok(());
        };
        let now = timestamp(Utc::now());
        if let Some(new_title) = title.map(str::trim).filter(|t| !t.is_empty())
            && !is_renamed
            && search_text.starts_with(&current_title)
        {
            let bounded: String = new_title.graphemes(true).take(200).collect();
            self.connection.execute(
                "UPDATE item SET title = ?, linkFetchedAt = ? WHERE id = ?",
                params![bounded, now, id.as_bytes()],
            )?;
        } else {
            self.connection.execute(
                "UPDATE item SET linkFetchedAt = ? WHERE id = ?",
                params![now, id.as_bytes()],
            )?;
        }
        Ok(())
    }

    pub fn site_icon_needs_refresh(&self, host: &str) -> Result<bool, PersistenceError> {
        let row: Option<(bool, String)> = self
            .connection
            .query_row(
                "SELECT length(data) > 0, CAST(fetchedAt AS TEXT) FROM siteIcon WHERE host = ?",
                [host],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((has_icon, fetched_at_str)) = row else {
            return Ok(true);
        };
        let lifetime_days = if has_icon { 30 } else { 7 };
        let parsed = chrono::NaiveDateTime::parse_from_str(&fetched_at_str, "%Y-%m-%d %H:%M:%S%.f")
            .or_else(|_| {
                chrono::NaiveDateTime::parse_from_str(&fetched_at_str, "%Y-%m-%d %H:%M:%S")
            })
            .ok();
        let Some(fetched) = parsed else {
            return Ok(true);
        };
        let age = Utc::now().signed_duration_since(fetched.and_utc());
        Ok(age > chrono::Duration::days(lifetime_days))
    }

    pub fn save_site_icon(&self, host: &str, png_data: &[u8]) -> Result<(), PersistenceError> {
        let now = timestamp(Utc::now());
        self.connection.execute(
            "INSERT OR REPLACE INTO siteIcon (host, data, fetchedAt) VALUES (?1, ?2, ?3)",
            params![host, png_data, now],
        )?;
        Ok(())
    }

    pub fn images_needing_recognition(
        &self,
        limit: usize,
    ) -> Result<Vec<PendingOcrImage>, PersistenceError> {
        let mut stmt = self.connection.prepare(
            "SELECT id, storage, bookmark, lastKnownPath, blobHash, contentHash, health
             FROM item
             WHERE kind = 'image' AND recognizedAt IS NULL AND deletedAt IS NULL AND isStack = 0
             ORDER BY createdAt DESC, rowID DESC LIMIT ?",
        )?;
        let rows = stmt.query_map([limit.max(1) as i64], |row| {
            Ok(PendingOcrImage {
                id: Uuid::from_bytes(row.get(0)?),
                storage: row.get(1)?,
                bookmark: row.get(2)?,
                last_known_path: row.get(3)?,
                blob_hash: row.get(4)?,
                content_hash: row.get(5)?,
                health: row.get(6)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn requeue_image_recognition(&self) -> Result<usize, PersistenceError> {
        self.connection
            .execute(
                "UPDATE item SET recognizedAt=NULL
                 WHERE kind='image' AND isStack=0 AND deletedAt IS NULL AND recognizedAt IS NOT NULL",
                [],
            )
            .map_err(Into::into)
    }
}

mod document;
#[cfg(test)]
mod document_tests;
mod rtf;

pub use document::extract_local_file_text;
pub(crate) use document::pdf_page_count;

pub(crate) fn is_cloud_placeholder_dataless(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
        const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
        const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
        let attrs = meta.file_attributes();
        return (attrs
            & (FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS))
            != 0;
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        const UF_DATALESS: u32 = 0x4000_0000;
        return (meta.st_flags() & UF_DATALESS) != 0;
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = meta;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wdrop_domain::{ClassificationScope, StorageMode, Zone};

    #[test]
    fn extracts_plain_text_html_and_rtf_and_unblocks_classification_pending_queue() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("store/wdrop.sqlite");
        let writer = DatabaseWriter::open(&db_path).unwrap();

        let txt_path = dir.path().join("invoice_2026.txt");
        fs::write(&txt_path, "Invoice #2026-09\nTotal due: $1,250.00").unwrap();
        let html_path = dir.path().join("notes.html");
        fs::write(
            &html_path,
            "<html><head><title>Hidden</title><script>evil()</script></head><body><h1>Quarterly Report</h1><p>Revenue &amp; margin</p></body></html>",
        )
        .unwrap();
        let rtf_path = dir.path().join("memo.rtf");
        fs::write(
            &rtf_path,
            r"{\rtf1\ansi{\fonttbl{\f0 Helvetica;}}\f0\fs24 Project kickoff\par Next steps}",
        )
        .unwrap();

        assert_eq!(
            extract_local_file_text(&html_path, "notes.html", 4000).as_deref(),
            Some("Quarterly Report\nRevenue & margin")
        );
        assert_eq!(
            extract_local_file_text(&rtf_path, "memo.rtf", 4000).as_deref(),
            Some("Project kickoff\nNext steps")
        );

        writer
            .file_lifecycle()
            .import_files(&[txt_path], Zone::Library, StorageMode::Copy, None)
            .unwrap();

        let scope = ClassificationScope {
            since: [None, Some(0.1), Some(0.1)],
            ignored_apps: Vec::new(),
            excerpt_length: 4000,
            epoch: 0,
        };
        let store = crate::ClassificationStore::open_read_only(&db_path).unwrap();
        // Before extraction, file has `blobHash IS NOT NULL` and `extractedAt IS NULL`, so classification waits:
        assert!(store.next(&scope).unwrap().is_none());

        // Run background extraction batch:
        let extracted_count = writer.process_extraction_batch(20, 4000).unwrap();
        assert_eq!(extracted_count, 1);

        // Now classification immediately picks up the file with `uti` and `text_excerpt` (without leaking disk path)!
        let candidate = store.next(&scope).unwrap().unwrap();
        assert_eq!(candidate.state["name"], "invoice_2026.txt");
        assert_eq!(candidate.state["uti"], "public.plain-text");
        assert_eq!(
            candidate.state["text_excerpt"],
            "Invoice #2026-09\nTotal due: $1,250.00"
        );
    }
}
