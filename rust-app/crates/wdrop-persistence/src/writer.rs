use crate::{PersistenceError, Representation, representations::Entry};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use std::path::{Path, PathBuf};
use uuid::Uuid;
use wdrop_domain::Zone;

type TrashHandler = dyn Fn(&Path) -> std::io::Result<()> + Send + Sync;

/// An explicit read/write connection. Selecting an imported copy for the Sheet only needs DatabaseReader.
pub struct DatabaseWriter {
    pub(crate) connection: Connection,
    pub(crate) root: PathBuf,
    // SetAside must never move a database while a writer is using it.
    _store_lock: std::fs::File,
    pub(crate) trash: Box<TrashHandler>,
}

pub(crate) fn timestamp(time: DateTime<Utc>) -> String {
    time.format("%Y-%m-%d %H:%M:%S%.3f").to_string()
}

// GRDB writes millisecond UTC strings. Older rows can contain Unix seconds or
// ISO dates with offsets. SQLite otherwise sorts every number before every string.
pub(crate) const CREATED_AT_SECONDS: &str = "CASE
    WHEN typeof(createdAt) IN ('integer', 'real') THEN createdAt
    WHEN typeof(createdAt) = 'text' THEN unixepoch(createdAt, 'subsec') END";

pub(crate) const EXTERNAL_PROCESSING_OPT_OUT: &str = "external-opt-out";

pub(crate) fn set_external_processing_policy(
    db: &Connection,
    row: i64,
    allow: bool,
) -> Result<(), PersistenceError> {
    db.execute(
        "UPDATE item SET
         category=CASE WHEN NOT ?1 AND categorySource='jev' THEN NULL ELSE category END,
         categorySource=CASE WHEN NOT ?1 AND categorySource='jev' THEN NULL ELSE categorySource END,
         classifiedAt=CASE WHEN NOT ?1 AND categorySource='jev' THEN NULL ELSE classifiedAt END,
         categoryConfidence=CASE WHEN NOT ?1 AND categorySource='jev' THEN NULL ELSE categoryConfidence END,
         categoryModel=CASE WHEN NOT ?1 AND categorySource='jev' THEN NULL ELSE categoryModel END,
         categorySuggestion=CASE WHEN NOT ?1 AND categorySource='jev' THEN NULL ELSE categorySuggestion END,
         classificationRequest=CASE WHEN ?1 THEN
             CASE WHEN classificationRequest=?2 THEN NULL ELSE classificationRequest END ELSE ?2 END,
         classificationForcesRequest=CASE WHEN ?1 THEN classificationForcesRequest ELSE 0 END,
         linkFetchedAt=CASE
             WHEN NOT ?1 AND kind='link' THEN COALESCE(linkFetchedAt,createdAt)
             WHEN ?1 AND classificationRequest=?2 AND kind='link' THEN NULL
             ELSE linkFetchedAt END
         WHERE rowID=?3 AND zone='clipboard'",
        rusqlite::params![allow, EXTERNAL_PROCESSING_OPT_OUT, row],
    )?;
    Ok(())
}

/// Metadata shared by format and file writes, including the original time on replay.
#[derive(Clone, Copy)]
pub(crate) struct Capture<'a> {
    pub id: Uuid,
    pub at: DateTime<Utc>,
    pub source_app: Option<&'a str>,
    pub source_app_name: Option<&'a str>,
    pub pending: bool,
    pub allow_external_processing: bool,
}

impl<'a> Capture<'a> {
    pub fn new(source_app: Option<&'a str>, source_app_name: Option<&'a str>) -> Self {
        Self {
            id: Uuid::new_v4(),
            at: Utc::now(),
            source_app,
            source_app_name,
            pending: false,
            allow_external_processing: true,
        }
    }

    /// The target of a deduplicated save can be edited, pinned or removed before
    /// cleanup. Only the capture ID identifies a completed save in all those cases.
    pub fn begin(
        self,
        writer: &DatabaseWriter,
    ) -> Result<Option<Transaction<'_>>, PersistenceError> {
        let tx = writer.transaction()?;
        if self.pending {
            let done = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM clipboardSaveReceipt WHERE captureID = ?1)
                    OR EXISTS (SELECT 1 FROM item WHERE id = ?1)",
                [self.id.as_bytes()],
                |row| row.get::<_, bool>(0),
            )?;
            if done {
                return Ok(None);
            }
            tx.execute(
                "INSERT INTO clipboardSaveReceipt (captureID) VALUES (?)",
                [self.id.as_bytes()],
            )?;
        }
        Ok(Some(tx))
    }

    pub fn update_duplicate(
        self,
        db: &Connection,
        id: i64,
        sensitive: bool,
    ) -> Result<i64, PersistenceError> {
        db.execute(
            &format!("UPDATE item SET createdAt = ?1, addedAt = NULL, sourceApp = ?2, sourceAppName = ?3,
             isSensitive = COALESCE(sensitivityOverride, ?4)
             WHERE rowID = ?5 AND (NOT ?6 OR {CREATED_AT_SECONDS} < unixepoch(?1, 'subsec'))"),
            params![timestamp(self.at), self.source_app, self.source_app_name, sensitive, id, self.pending],
        )?;
        Ok(id)
    }
}

impl DatabaseWriter {
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn database_path(&self) -> PathBuf {
        self.connection
            .path()
            .map(PathBuf::from)
            .unwrap_or_else(|| self.root.join("wdrop.sqlite"))
    }

    pub fn open(database: &Path) -> Result<Self, PersistenceError> {
        Self::open_with_trash(database, crate::content::trash)
    }

    /// Supply an isolated Trash destination when running a fixture store.
    pub fn open_with_trash(
        database: &Path,
        trash: impl Fn(&Path) -> std::io::Result<()> + Send + Sync + 'static,
    ) -> Result<Self, PersistenceError> {
        let root = database.parent().unwrap_or(Path::new("."));
        let (store_lock, _operation) = crate::lifecycle::prepare_store(root, database)?;
        let mut connection = Connection::open(database)?;
        connection.pragma_update(None, "foreign_keys", true)?;
        connection.pragma_update(None, "temp_store", "MEMORY")?;
        crate::migrations::migrate(&mut connection, database)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        crate::reader::register_query_functions(&connection)?;
        crate::lan::observe(&connection, database);
        let writer = Self {
            connection,
            root: root.to_owned(),
            _store_lock: store_lock,
            trash: Box::new(trash),
        };
        crate::migrations::reconcile_backups(&root.join("backups"));
        writer.recover_locked()?;
        Ok(writer)
    }

    pub(crate) fn transaction(&self) -> Result<Transaction<'_>, PersistenceError> {
        crate::lan::observe(&self.connection, &self.database_path());
        Ok(Transaction::new_unchecked(
            &self.connection,
            TransactionBehavior::Immediate,
        )?)
    }

    pub fn save_clipboard_text(
        &self,
        text: &str,
        source_app: Option<&str>,
        source_app_name: Option<&str>,
    ) -> Result<Option<i64>, PersistenceError> {
        self.save_clipboard(
            &[Representation::plain_text(text)],
            source_app,
            source_app_name,
        )
    }

    pub fn save_clipboard(
        &self,
        formats: &[Representation],
        source_app: Option<&str>,
        source_app_name: Option<&str>,
    ) -> Result<Option<i64>, PersistenceError> {
        let Some(entry) = Entry::new(formats) else {
            return Ok(None);
        };
        self.store_clipboard(&entry, Capture::new(source_app, source_app_name))
    }

    pub(crate) fn store_clipboard(
        &self,
        entry: &Entry<'_>,
        capture: Capture<'_>,
    ) -> Result<Option<i64>, PersistenceError> {
        let Some(db) = capture.begin(self)? else {
            return Ok(None);
        };
        let duplicate = db
            .query_row(
                &format!(
                    "SELECT rowID FROM item WHERE zone = 'clipboard' AND parentRowID IS NULL
                 AND deletedAt IS NULL AND storage = 'copy' AND isStack = 0 AND blobHash IS NULL
                 AND contentHash = ? ORDER BY {CREATED_AT_SECONDS} DESC, rowID DESC LIMIT 1"
                ),
                [&entry.hash],
                |row| row.get::<_, i64>(0),
            )
            .optional()?;
        let id = match duplicate {
            Some(id) => capture.update_duplicate(&db, id, entry.sensitive)?,
            None => entry.insert(&db, Zone::Clipboard, capture)?,
        };
        crate::lan::captured(&db, id, capture.at, capture.allow_external_processing)?;
        set_external_processing_policy(&db, id, capture.allow_external_processing)?;
        db.commit()?;
        Ok(Some(id))
    }

    pub fn add_text(&self, text: &str, collection: Option<Uuid>) -> Result<i64, PersistenceError> {
        self.add_content(
            &[Representation::plain_text(text)],
            Zone::Library,
            collection,
            None,
            None,
        )
        .map(|(row, _)| row)
    }

    /// Insert a distinct drop or authored entry. File URLs go through FileLifecycle.
    pub fn add_content(
        &self,
        formats: &[Representation],
        zone: Zone,
        collection: Option<Uuid>,
        source_app: Option<&str>,
        source_app_name: Option<&str>,
    ) -> Result<(i64, Uuid), PersistenceError> {
        let zone = if collection.is_some() {
            Zone::Library
        } else {
            zone
        };
        if zone == Zone::Clipboard || formats.iter().any(|f| f.type_id == "public.file-url") {
            return Err(PersistenceError::ItemUnavailable);
        }
        let entry = Entry::new(formats).ok_or(PersistenceError::ItemUnavailable)?;
        let capture = Capture::new(source_app, source_app_name);
        let db = self.transaction()?;
        let id = entry.insert(&db, zone, capture)?;
        if let Some(collection) = collection {
            crate::collections::add_items(&db, &[id], collection)?;
        }
        db.commit()?;
        Ok((id, capture.id))
    }

    pub fn pin(&self, row_ids: &[i64]) -> Result<(), PersistenceError> {
        let db = self.transaction()?;
        let now = timestamp(Utc::now());
        for id in crate::files::selection_roots(&db, row_ids)? {
            crate::files::detach_member(&db, id)?;
            let changed = db.execute(
                "UPDATE item SET addedAt = COALESCE(addedAt, createdAt), createdAt = ?, zone = 'library'
                 WHERE rowID = ? AND zone != 'library' AND deletedAt IS NULL",
                params![now, id],
            )?;
            if changed > 0 {
                db.execute(
                    "UPDATE item SET zone = 'library' WHERE parentRowID = ?",
                    [id],
                )?;
            }
        }
        db.commit()?;
        Ok(())
    }

    pub fn mark_deleted(&self, row_ids: &[i64]) -> Result<(), PersistenceError> {
        let db = self.transaction()?;
        let now = timestamp(Utc::now());
        for id in crate::files::selection_roots(&db, row_ids)? {
            crate::files::detach_member(&db, id)?;
            db.execute("UPDATE item SET deletedAt = ?1 WHERE (rowID = ?2 OR parentRowID = ?2) AND deletedAt IS NULL", params![now, id])?;
        }
        db.commit()?;
        Ok(())
    }

    pub fn restore(&self, row_ids: &[i64]) -> Result<(), PersistenceError> {
        let db = self.transaction()?;
        for id in row_ids {
            db.execute(
                "UPDATE item SET deletedAt = NULL WHERE rowID = ?1 OR parentRowID = ?1",
                [id],
            )?;
        }
        db.commit()?;
        Ok(())
    }

    pub fn mark_used(
        &self,
        ids: &[Uuid],
        moves_to_front: bool,
        now: DateTime<Utc>,
    ) -> Result<(), PersistenceError> {
        let db = self.transaction()?;
        Self::mark_used_in(&db, ids, moves_to_front, now)?;
        db.commit()?;
        Ok(())
    }

    pub(crate) fn mark_used_in(
        db: &Connection,
        ids: &[Uuid],
        moves_to_front: bool,
        now: DateTime<Utc>,
    ) -> Result<(), PersistenceError> {
        for (offset, id) in ids.iter().enumerate() {
            let time = timestamp(now - chrono::Duration::milliseconds(offset as i64));
            db.execute(
                "UPDATE item SET lastUsedAt = MAX(lastUsedAt, ?1), useCount = useCount + 1,
                 addedAt = CASE WHEN ?2 AND zone = 'clipboard' AND createdAt <= ?1 THEN COALESCE(addedAt, createdAt) ELSE addedAt END,
                 createdAt = CASE WHEN ?2 AND zone = 'clipboard' THEN MAX(createdAt, ?1) ELSE createdAt END
                 WHERE deletedAt IS NULL AND (id = ?3 OR rowID = (SELECT parentRowID FROM item WHERE id = ?3 AND deletedAt IS NULL))",
                params![time, moves_to_front, id.as_bytes()],
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DatabaseReader, Representation};
    use std::fs;
    use tempfile::tempdir;
    use wdrop_domain::{StorageMode, Zone};

    #[test]
    fn clipboard_text_is_deduplicated_and_round_trips_its_original_format() {
        let database_dir = tempdir().unwrap();
        let database = database_dir.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&database).unwrap();
        let first = writer
            .save_clipboard_text("same text", Some("com.example.editor"), Some("Editor"))
            .unwrap()
            .unwrap();
        let second = writer
            .save_clipboard_text("same text", Some("com.example.editor"), Some("Editor"))
            .unwrap()
            .unwrap();
        assert_eq!(first, second);
        drop(writer);

        let reader = DatabaseReader::open(&database).unwrap();
        let formats = reader.representations(first).unwrap();
        assert_eq!(formats, vec![Representation::plain_text("same text")]);
        assert_eq!(
            reader
                .recent_items(Zone::Clipboard.as_db_value(), 10)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn file_reference_and_copy_paths_are_recoverable() {
        let database_dir = tempdir().unwrap();
        let source_dir = tempdir().unwrap();
        let source = source_dir.path().join("fixture.txt");
        fs::write(&source, b"fixture contents").unwrap();
        let database = database_dir.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&database).unwrap();
        let reference = writer
            .import_files(
                std::slice::from_ref(&source),
                Zone::Shelf,
                StorageMode::Reference,
                None,
            )
            .unwrap();
        let copy = writer
            .import_files(
                std::slice::from_ref(&source),
                Zone::Library,
                StorageMode::Copy,
                None,
            )
            .unwrap();
        drop(writer);

        let reader = DatabaseReader::open(&database).unwrap();
        assert_eq!(
            reader.file_paths(reference).unwrap(),
            vec![source.canonicalize().unwrap()]
        );
        let copied = reader.file_paths(copy).unwrap();
        assert_eq!(copied.len(), 1);
        assert_eq!(fs::read(&copied[0]).unwrap(), b"fixture contents");
        assert_eq!(
            copied[0]
                .parent()
                .and_then(|directory| directory.parent())
                .and_then(|directory| directory.file_name())
                .and_then(|name| name.to_str()),
            Some("outbox")
        );
    }

    #[test]
    fn deletion_can_be_restored_and_readers_observe_external_commits() {
        let database_dir = tempdir().unwrap();
        let database = database_dir.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&database).unwrap();
        let reader = DatabaseReader::open(&database).unwrap();
        let before = reader.data_version().unwrap();
        let id = writer
            .save_clipboard_text("observe me", None, None)
            .unwrap()
            .unwrap();
        assert!(reader.data_version().unwrap() > before);
        writer.mark_deleted(&[id]).unwrap();
        assert!(
            reader
                .recent_items(Zone::Clipboard.as_db_value(), 10)
                .unwrap()
                .is_empty()
        );
        writer.restore(&[id]).unwrap();
        assert_eq!(
            reader
                .recent_items(Zone::Clipboard.as_db_value(), 10)
                .unwrap()[0]
                .row_id,
            id
        );
    }
}
