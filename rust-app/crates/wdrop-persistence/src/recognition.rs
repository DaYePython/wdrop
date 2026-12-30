use crate::{
    DEFAULT_EXCERPT_LIMIT, DatabaseWriter, LocalTextRecognizer, PendingOcrImage, PersistenceError,
    content, extraction::is_cloud_placeholder_dataless, files::refresh_stack, filesystem::is_image,
    writer::timestamp,
};
use chrono::Utc;
use rusqlite::{OptionalExtension, params};
use std::path::Path;
use unicode_segmentation::UnicodeSegmentation;

const MAX_IMAGE_BYTES: i64 = 64 * 1024 * 1024;

impl DatabaseWriter {
    pub fn process_recognition_batch(
        &self,
        recognizer: &dyn LocalTextRecognizer,
        limit: usize,
    ) -> Result<usize, PersistenceError> {
        if limit == 0 || !recognizer.is_available() {
            return Ok(0);
        }
        let mut completed = 0;
        for image in self.images_needing_recognition(limit)? {
            if image.storage == "reference" {
                self.check_reference_health(image.id)?;
            }
            let text = if image.blob_hash.is_some() || image.storage == "reference" {
                self.recognize_file(&image, recognizer)
            } else {
                self.recognize_clipboard(&image, recognizer)?
            };
            completed += usize::from(self.save_recognition(&image, text.as_deref())?);
        }
        Ok(completed)
    }

    fn recognize_file(
        &self,
        image: &PendingOcrImage,
        recognizer: &dyn LocalTextRecognizer,
    ) -> Option<String> {
        let path = if let Some(hash) = &image.blob_hash {
            content::blob_path(&self.root, hash).ok()?
        } else {
            content::resolve_reference(image.bookmark.as_deref(), image.last_known_path.as_deref())
                .ok()?
        };
        if is_cloud_placeholder_dataless(&path)
            || !path.is_file()
            || path.metadata().ok()?.len() > MAX_IMAGE_BYTES as u64
        {
            return None;
        }
        recognizer.recognize(&path, None)
    }

    fn recognize_clipboard(
        &self,
        image: &PendingOcrImage,
        recognizer: &dyn LocalTextRecognizer,
    ) -> Result<Option<String>, PersistenceError> {
        let mut metadata = self.connection.prepare(
            "SELECT itemIndex, position, type FROM representation
             WHERE itemRowID = (SELECT rowID FROM item WHERE id=?) AND length(data) BETWEEN 1 AND ?
             ORDER BY itemIndex, position",
        )?;
        let candidates = metadata
            .query_map(params![image.id.as_bytes(), MAX_IMAGE_BYTES], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut texts = Vec::new();
        let mut previous = None;
        for (index, position, kind) in candidates {
            if previous == Some(index) || !is_image(&kind) {
                continue;
            }
            let bytes: Option<Vec<u8>> = self.connection.query_row(
                "SELECT data FROM representation WHERE itemRowID = (SELECT rowID FROM item WHERE id=?)
                 AND itemIndex=? AND position=? AND type=? AND length(data) BETWEEN 1 AND ?",
                params![image.id.as_bytes(), index, position, kind, MAX_IMAGE_BYTES],
                |row| row.get(0),
            ).optional()?;
            if let Some(bytes) = bytes
                && let Some(text) = recognizer.recognize(Path::new(""), Some(&bytes))
            {
                previous = Some(index);
                texts.push(text);
            }
        }
        Ok((!texts.is_empty()).then(|| texts.join("\n")))
    }

    fn save_recognition(
        &self,
        image: &PendingOcrImage,
        text: Option<&str>,
    ) -> Result<bool, PersistenceError> {
        let text = text
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| {
                normalize_recognized_text(value)
                    .graphemes(true)
                    .take(DEFAULT_EXCERPT_LIMIT)
                    .collect::<String>()
            });
        let transaction = self.transaction()?;
        let updated = transaction.query_row(
            "UPDATE item SET recognizedText=COALESCE(?, recognizedText), recognizedAt=?
             WHERE id=? AND kind='image' AND isStack=0 AND recognizedAt IS NULL AND deletedAt IS NULL
             AND storage=? AND bookmark IS ? AND lastKnownPath IS ? AND blobHash IS ?
             AND contentHash IS ? AND health IS ? RETURNING parentRowID",
            params![text, timestamp(Utc::now()), image.id.as_bytes(), image.storage,
                image.bookmark, image.last_known_path, image.blob_hash, image.content_hash, image.health],
            |row| row.get::<_, Option<i64>>(0),
        ).optional()?;
        if let Some(Some(parent)) = updated {
            refresh_stack(&transaction, parent, true)?;
        }
        transaction.commit()?;
        Ok(updated.is_some())
    }
}

fn normalize_recognized_text(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut previous = None;
    let mut pending_space = None;
    for character in text.chars() {
        if character.is_whitespace() {
            if matches!(
                character,
                '\n' | '\r' | '\u{000B}' | '\u{000C}' | '\u{0085}' | '\u{2028}' | '\u{2029}'
            ) {
                pending_space = Some('\n');
            } else if pending_space.is_none() {
                pending_space = Some(' ');
            }
            continue;
        }
        let between_cjk =
            pending_space == Some(' ') && previous.is_some_and(is_cjk) && is_cjk(character);
        if let Some(separator) = pending_space.take()
            && !output.is_empty()
            && !between_cjk
        {
            output.push(separator);
        }
        output.push(character);
        previous = Some(character);
    }
    output
}

pub(crate) fn normalize_legacy_ocr(db: &rusqlite::Connection) -> Result<(), PersistenceError> {
    let mut last_row_id = 0_i64;
    loop {
        let rows = {
            let mut query = db.prepare(
                "SELECT rowID, recognizedText FROM item
                 WHERE rowID > ? AND recognizedText IS NOT NULL ORDER BY rowID LIMIT 1_000",
            )?;
            query
                .query_map([last_row_id], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?
        };
        if rows.is_empty() {
            return Ok(());
        }
        for (row_id, text) in rows {
            last_row_id = row_id;
            let normalized = normalize_recognized_text(&text);
            if normalized != text {
                db.execute(
                    "UPDATE item SET recognizedText=? WHERE rowID=?",
                    params![normalized, row_id],
                )?;
            }
        }
    }
}

fn is_cjk(character: char) -> bool {
    matches!(
        character as u32,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2FA1F
            | 0x30000..=0x323AF
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::UnavailableTextRecognizer;
    use uuid::Uuid;

    struct FixtureRecognizer;

    impl LocalTextRecognizer for FixtureRecognizer {
        fn is_available(&self) -> bool {
            true
        }

        fn recognize(&self, path: &Path, data: Option<&[u8]>) -> Option<String> {
            match data {
                Some(bytes) => std::str::from_utf8(bytes).ok().map(str::to_owned),
                None => std::fs::read_to_string(path).ok(),
            }
        }
    }

    fn insert_image(writer: &DatabaseWriter) -> i64 {
        writer.connection.execute(
            "INSERT INTO item (id, zone, storage, kind, title, searchText, isSensitive, isPreviewOnly,
             createdAt, lastUsedAt, useCount, syncVersion)
             VALUES (?, 'clipboard', 'copy', 'image', 'picture', 'picture', 0, 0,
             CURRENT_TIMESTAMP, CURRENT_TIMESTAMP, 1, 0)", [Uuid::new_v4().as_bytes()],
        ).unwrap();
        writer.connection.last_insert_rowid()
    }

    #[test]
    fn clipboard_images_are_indexed_once_per_group_and_only_for_search() {
        let dir = tempfile::tempdir().unwrap();
        let writer = DatabaseWriter::open(&dir.path().join("wdrop.sqlite")).unwrap();
        let row = insert_image(&writer);
        for (index, position, kind, data) in [
            (0, 0, "public.utf8-plain-text", &b"ignored"[..]),
            (0, 1, "public.png", &[255][..]),
            (0, 2, "public.tiff", b"first"),
            (0, 3, "public.png", b"duplicate"),
            (1, 0, "public.png", b"second"),
        ] {
            writer.connection.execute(
                "INSERT INTO representation(itemRowID,itemIndex,position,type,data) VALUES (?,?,?,?,?)",
                params![row, index, position, kind, data],
            ).unwrap();
        }
        assert_eq!(
            writer
                .process_recognition_batch(&UnavailableTextRecognizer, 10)
                .unwrap(),
            0
        );
        assert_eq!(
            writer
                .process_recognition_batch(&FixtureRecognizer, 10)
                .unwrap(),
            1
        );
        assert_eq!(
            writer
                .process_recognition_batch(&FixtureRecognizer, 10)
                .unwrap(),
            0
        );
        let fields: (String, String) = writer
            .connection
            .query_row(
                "SELECT searchText, recognizedText FROM item WHERE rowID IN
             (SELECT rowid FROM item_fts WHERE item_fts MATCH 'second')",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(fields, ("picture".into(), "first\nsecond".into()));
    }

    #[test]
    fn stale_results_and_failed_retries_preserve_previous_text() {
        let dir = tempfile::tempdir().unwrap();
        let writer = DatabaseWriter::open(&dir.path().join("wdrop.sqlite")).unwrap();
        let row = insert_image(&writer);
        let snapshot = writer.images_needing_recognition(1).unwrap().remove(0);
        writer
            .connection
            .execute(
                "UPDATE item SET contentHash='new', recognizedText='prior' WHERE rowID=?",
                [row],
            )
            .unwrap();
        assert!(!writer.save_recognition(&snapshot, Some("stale")).unwrap());
        assert_eq!(
            writer
                .process_recognition_batch(&FixtureRecognizer, 1)
                .unwrap(),
            1
        );
        let value: String = writer
            .connection
            .query_row(
                "SELECT recognizedText FROM item WHERE rowID=?",
                [row],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(value, "prior");
    }

    #[test]
    fn requeueing_keeps_previous_text_until_a_new_result_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let writer = DatabaseWriter::open(&dir.path().join("wdrop.sqlite")).unwrap();
        let row = insert_image(&writer);
        let snapshot = writer.images_needing_recognition(1).unwrap().remove(0);
        assert!(
            writer
                .save_recognition(&snapshot, Some("previous result"))
                .unwrap()
        );

        assert_eq!(writer.requeue_image_recognition().unwrap(), 1);
        assert_eq!(writer.images_needing_recognition(1).unwrap().len(), 1);
        let stored: (Option<String>, Option<String>) = writer
            .connection
            .query_row(
                "SELECT recognizedText, recognizedAt FROM item WHERE rowID=?",
                [row],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored.0.as_deref(), Some("previous result"));
        assert_eq!(stored.1, None);
    }

    #[test]
    fn recognized_cjk_text_ignores_ocr_spaces_and_keeps_line_breaks() {
        let dir = tempfile::tempdir().unwrap();
        let writer = DatabaseWriter::open(&dir.path().join("wdrop.sqlite")).unwrap();
        let row = insert_image(&writer);
        let snapshot = writer.images_needing_recognition(1).unwrap().remove(0);

        assert!(
            writer
                .save_recognition(&snapshot, Some("年 人 百 万 of high income\n家庭 收 入"))
                .unwrap()
        );
        let recognized: String = writer
            .connection
            .query_row(
                "SELECT recognizedText FROM item WHERE rowID=?",
                [row],
                |row| row.get(0),
            )
            .unwrap();
        let matches: i64 = writer
            .connection
            .query_row(
                "SELECT COUNT(*) FROM item_fts WHERE item_fts MATCH ?",
                ["\"年人百万\""],
                |row| row.get(0),
            )
            .unwrap();

        assert_eq!(recognized, "年人百万 of high income\n家庭收入");
        assert_eq!(matches, 1);
    }
}
