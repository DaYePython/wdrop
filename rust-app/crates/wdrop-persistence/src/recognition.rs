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
                value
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
}
