use crate::{DatabaseReader, ItemSummary, PersistenceError, Representation};
use rusqlite::OptionalExtension;
use std::path::Path;
use uuid::Uuid;

pub struct ClipboardExport {
    pub formats: Vec<Representation>,
    pub included: Vec<Uuid>,
}

impl DatabaseReader {
    /// Resolve the displayed UUIDs and read their original data in a single snapshot.
    /// SQLite may reuse a rowID after the corresponding card disappears.
    pub fn clipboard_export(
        &self,
        selection: &[ItemSummary],
        plain_text: bool,
        outbox: &Path,
    ) -> Result<ClipboardExport, PersistenceError> {
        let mut exports = Vec::new();
        let root = self
            .connection
            .path()
            .and_then(|path| Path::new(path).parent());
        let _guard = match root {
            Some(root)
                if outbox == root.join("outbox") && selection.iter().any(|item| item.is_file) =>
            {
                Some(crate::FileOperationGuard::acquire(root)?)
            }
            _ => None,
        };
        let tx = self.connection.unchecked_transaction()?;
        let mut formats = Vec::new();
        let mut included = Vec::new();
        let mut lines = Vec::new();
        let is_text = |item: &ItemSummary| !item.is_file && item.kind != "image";
        let join_text = selection.len() > 1 && selection.iter().any(is_text);
        let mut next_index = 0;
        for item in selection {
            if join_text && !is_text(item) {
                continue;
            }
            let id = item.id.ok_or(PersistenceError::ItemUnavailable)?;
            let row_id = tx.query_row(
                "SELECT rowID FROM item WHERE id = ? AND deletedAt IS NULL AND kind = ?
                 AND (storage != 'copy' OR blobHash IS NOT NULL OR isStack) = ? AND isSensitive = ?",
                rusqlite::params![id.as_bytes(),item.kind,item.is_file,item.is_sensitive],
                |row| row.get::<_,i64>(0),
            ).optional()?.ok_or(PersistenceError::ItemUnavailable)?;
            if item.is_file {
                let paths = match self.file_paths_into(row_id, outbox, &mut exports) {
                    Ok(paths) => paths,
                    Err(PersistenceError::ItemUnavailable) if selection.len() > 1 => continue,
                    Err(error) => return Err(error),
                };
                for path in paths {
                    let url = url::Url::from_file_path(path)
                        .map_err(|_| PersistenceError::ItemUnavailable)?;
                    formats.push(Representation {
                        item_index: next_index,
                        type_id: "public.file-url".into(),
                        data: url.as_str().as_bytes().to_vec(),
                    });
                    next_index += 1;
                }
            } else {
                let original = self.representations(row_id)?;
                if join_text || (selection.len() == 1 && (plain_text || original.is_empty())) {
                    let text = match original
                        .iter()
                        .find(|format| format.type_id == "public.utf8-plain-text")
                    {
                        Some(format) => String::from_utf8_lossy(&format.data).into_owned(),
                        None => self
                            .search_text(row_id)?
                            .ok_or(PersistenceError::ItemUnavailable)?,
                    };
                    if text.is_empty() {
                        return Err(PersistenceError::ItemUnavailable);
                    }
                    lines.push(text);
                } else {
                    if original.is_empty() {
                        continue;
                    }
                    let start = next_index;
                    for mut format in original {
                        format.item_index = format
                            .item_index
                            .checked_add(start)
                            .ok_or(PersistenceError::ItemUnavailable)?;
                        next_index = format
                            .item_index
                            .checked_add(1)
                            .ok_or(PersistenceError::ItemUnavailable)?;
                        formats.push(format);
                    }
                }
            }
            included.push(id);
        }
        if !lines.is_empty() {
            formats.push(Representation::plain_text(&lines.join("\n")));
        }
        if formats.is_empty() {
            return Err(PersistenceError::ItemUnavailable);
        }
        tx.commit()?;
        for directory in exports {
            let _ = directory.keep();
        }
        Ok(ClipboardExport { formats, included })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DatabaseWriter;
    use std::fs;
    use wdrop_domain::{StorageMode, Zone};

    #[test]
    fn mixed_selection_uses_full_text_in_selection_order_and_only_counts_included_items() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&path).unwrap();
        let full = format!("  {} end  ", "🦀".repeat(1100));
        let rich = [
            Representation {
                item_index: 0,
                type_id: "public.html".into(),
                data: b"<p>body</p>".to_vec(),
            },
            Representation::plain_text(&full),
        ];
        let first = writer.save_clipboard(&rich, None, None).unwrap().unwrap();
        let image = writer
            .save_clipboard(
                &[Representation {
                    item_index: 0,
                    type_id: "public.png".into(),
                    data: vec![1, 2, 3],
                }],
                None,
                None,
            )
            .unwrap()
            .unwrap();
        let last = writer
            .save_clipboard_text("second", None, None)
            .unwrap()
            .unwrap();
        let reader = DatabaseReader::open(&path).unwrap();
        let items = reader.recent_items("clipboard", 10).unwrap();
        let select = |id| items.iter().find(|item| item.row_id == id).unwrap().clone();
        let outbox = dir.path().join("outbox");
        assert!(select(first).is_text_truncated);
        assert_eq!(
            reader
                .clipboard_export(&[select(first)], false, &outbox)
                .unwrap()
                .formats,
            rich
        );
        assert_eq!(
            reader
                .clipboard_export(&[select(first)], true, &outbox)
                .unwrap()
                .formats,
            [Representation::plain_text(&full)]
        );
        let export = reader
            .clipboard_export(
                &[select(first), select(image), select(last)],
                false,
                &outbox,
            )
            .unwrap();
        assert_eq!(
            export.formats,
            [Representation::plain_text(&format!("{full}\nsecond"))]
        );
        assert_eq!(
            export.included,
            [select(first).id.unwrap(), select(last).id.unwrap()]
        );
        writer
            .mark_used(
                &export.included,
                true,
                chrono::Utc::now() + chrono::Duration::seconds(1),
            )
            .unwrap();
        let ordered = reader.recent_items("clipboard", 10).unwrap();
        assert_eq!(
            ordered.iter().map(|row| row.row_id).collect::<Vec<_>>(),
            [first, last, image]
        );
        assert!(!outbox.exists());
    }

    #[test]
    fn stale_card_cannot_replay_or_mark_a_replacement_at_the_same_row_id() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&path).unwrap();
        let id = writer
            .save_clipboard_text("old", None, None)
            .unwrap()
            .unwrap();
        let reader = DatabaseReader::open(&path).unwrap();
        let stale = reader.recent_items("clipboard", 1).unwrap();
        writer
            .connection
            .execute("DELETE FROM item WHERE rowID=?", [id])
            .unwrap();
        assert_eq!(
            writer.save_clipboard_text("new", None, None).unwrap(),
            Some(id)
        );
        assert!(matches!(
            reader.clipboard_export(&stale, false, dir.path()),
            Err(PersistenceError::ItemUnavailable)
        ));
        writer
            .mark_used(&[stale[0].id.unwrap()], true, chrono::Utc::now())
            .unwrap();
        assert_eq!(
            writer
                .connection
                .query_row("SELECT useCount FROM item", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn failed_stack_import_removes_new_blobs_and_preserves_shared_files_and_sources() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        let path = store.join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&path).unwrap();
        let first = dir.path().join("first.txt");
        let second = dir.path().join("second.txt");
        fs::write(&first, b"existing").unwrap();
        fs::write(&second, b"new").unwrap();
        let existing = writer
            .import_files(
                std::slice::from_ref(&first),
                Zone::Library,
                StorageMode::Copy,
                None,
            )
            .unwrap();
        let batch = [first, second];
        assert!(matches!(
            writer.import_files(
                &batch,
                Zone::Library,
                StorageMode::Copy,
                Some(Uuid::new_v4())
            ),
            Err(PersistenceError::CollectionUnavailable)
        ));
        let reader = DatabaseReader::open(&path).unwrap();
        assert_eq!(reader.recent_items("library", 10).unwrap().len(), 1);
        assert_eq!(
            reader
                .connection
                .query_row("SELECT count(*) FROM item", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(fs::read(&batch[0]).unwrap(), b"existing");
        assert_eq!(fs::read(&batch[1]).unwrap(), b"new");
        let blobs = fs::read_dir(store.join("blobs"))
            .unwrap()
            .map(|d| fs::read_dir(d.unwrap().path()).unwrap().count())
            .sum::<usize>();
        assert_eq!(blobs, 1);
        let rows = reader.recent_items("library", 1).unwrap();
        assert_eq!(rows[0].row_id, existing);
        let external = dir.path().join("external");
        let export = reader.clipboard_export(&rows, false, &external).unwrap();
        let url = url::Url::parse(std::str::from_utf8(&export.formats[0].data).unwrap()).unwrap();
        let file = url.to_file_path().unwrap();
        assert!(file.starts_with(&external));
        assert_eq!(fs::read(file).unwrap(), b"existing");
        assert!(!store.join("outbox").exists());
    }
}
