use super::{FileLifecycle, FileProgress, require_volume};
use crate::{DatabaseWriter, PersistenceError, content, files};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;
use uuid::Uuid;
use wdrop_domain::{ReferenceHealth, StorageMode, file_paths_fingerprint};

#[derive(PartialEq)]
struct Reference {
    id: Uuid,
    path: Option<String>,
    bookmark: Option<Vec<u8>>,
    parent: Option<i64>,
}

fn references(db: &Connection, id: Uuid) -> Result<Vec<Reference>, PersistenceError> {
    let mut query = db.prepare(
        "SELECT f.id, f.lastKnownPath, f.bookmark, f.parentRowID, f.storage, f.deletedAt IS NULL
        FROM item root JOIN item f ON (root.isStack AND f.parentRowID=root.rowID)
             OR (NOT root.isStack AND f.rowID=root.rowID)
        WHERE root.id=? AND root.storage='reference' AND root.deletedAt IS NULL ORDER BY f.rowID",
    )?;
    let mut rows = query.query([id.as_bytes()])?;
    let mut files = Vec::new();
    while let Some(row) = rows.next()? {
        if row.get::<_, String>(4)? != "reference" || !row.get::<_, bool>(5)? {
            return Err(PersistenceError::ItemUnavailable);
        }
        files.push(Reference {
            id: Uuid::from_slice(&row.get::<_, Vec<u8>>(0)?)
                .map_err(|_| PersistenceError::ItemUnavailable)?,
            path: row.get(1)?,
            bookmark: row.get(2)?,
            parent: row.get(3)?,
        });
    }
    if files.is_empty() {
        return Err(PersistenceError::ItemUnavailable);
    }
    Ok(files)
}

impl crate::DatabaseReader {
    pub fn reference_health(&self, id: Uuid) -> Result<Option<ReferenceHealth>, PersistenceError> {
        if !self.query_schema.has_item_column("health") {
            return Ok(None);
        }
        let state = self
            .connection
            .query_row(
                "SELECT health FROM item WHERE id=? AND storage='reference'",
                [id.as_bytes()],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten();
        Ok(match state.as_deref() {
            Some("ok") => Some(ReferenceHealth::Ok),
            Some("relocated") => Some(ReferenceHealth::Relocated),
            Some("missing") => Some(ReferenceHealth::Missing),
            Some("unavailable") => Some(ReferenceHealth::Unavailable),
            _ => None,
        })
    }
}

impl DatabaseWriter {
    pub fn relocate_reference(&self, id: Uuid, path: &Path) -> Result<(), PersistenceError> {
        self.file_lifecycle().relocate(id, path)
    }

    /// Check bookmarks without UI or mounting disks. Recheck the snapshot under
    /// the writer lock so a concurrent relocation can never be undone by a scan.
    pub fn check_reference_health(&self, id: Uuid) -> Result<ReferenceHealth, PersistenceError> {
        let _operation = self.file_operation_guard()?;
        let files = references(&self.connection, id)?;
        let mut results = Vec::new();
        let mut aggregate = ReferenceHealth::Ok;
        for file in &files {
            let resolved = file
                .bookmark
                .as_deref()
                .and_then(content::resolve_bookmark)
                .filter(|(path, _)| path.exists());
            let last = file.path.as_deref().map(Path::new);
            let mut change = None;
            let health = if let Some((path, stale)) = resolved {
                if stale || last.and_then(|p| p.canonicalize().ok()).as_ref() != Some(&path) {
                    let bookmark = content::bookmark(&path)
                        .ok()
                        .flatten()
                        .or_else(|| file.bookmark.clone());
                    change = Some((path, bookmark));
                }
                "ok"
            } else if last.is_some_and(|path| require_volume(path).is_err()) {
                if aggregate == ReferenceHealth::Ok {
                    aggregate = ReferenceHealth::Unavailable;
                }
                "unavailable"
            } else if file.bookmark.is_none() && last.is_some_and(|p| p.is_absolute() && p.exists())
            {
                "ok"
            } else {
                aggregate = ReferenceHealth::Missing;
                "missing"
            };
            results.push((health, change));
        }
        let db = self.transaction()?;
        if references(&db, id)? != files {
            return Err(PersistenceError::ItemUnavailable);
        }
        let mut changed = false;
        for (file, (health, change)) in files.iter().zip(results) {
            if let Some((path, bookmark)) = change {
                changed = true;
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or(PersistenceError::ItemUnavailable)?;
                db.execute("UPDATE item SET bookmark=?1, lastKnownPath=?2, title=CASE WHEN isRenamed THEN title ELSE ?3 END,
                    searchText=?2 || CASE WHEN instr(searchText, char(10))>0 THEN substr(searchText, instr(searchText, char(10))) ELSE '' END
                    WHERE id=?4", params![bookmark, path.to_str(), name, file.id.as_bytes()])?;
            }
            changed |= db.execute("UPDATE item SET health=?1,
                extractedAt=CASE WHEN ?1='ok' AND instr(searchText, char(10))=0 THEN NULL ELSE extractedAt END,
                recognizedAt=CASE WHEN ?1='ok' AND kind='image' AND recognizedText IS NULL THEN NULL ELSE recognizedAt END
                WHERE id=?2 AND health IS NOT ?1", params![health, file.id.as_bytes()])? > 0;
        }
        if changed && let Some(parent) = files[0].parent {
            files::refresh_stack(&db, parent, false)?;
        }
        db.commit()?;
        Ok(aggregate)
    }
}

impl FileLifecycle<'_> {
    pub fn relocate(&self, id: Uuid, path: &Path) -> Result<(), PersistenceError> {
        let operation = self.writer.file_operation_guard()?;
        self.check(FileProgress::Preparing { index: 0, total: 1 })?;
        let root = self.writer.root.canonicalize()?;
        let file = content::prepare_with_progress(
            path,
            &root,
            StorageMode::Reference,
            &operation,
            self.progress,
        )?;
        self.check(FileProgress::Committing)?;
        let db = self.writer.transaction()?;
        let parent = db.query_row("SELECT parentRowID FROM item WHERE id=? AND storage='reference' AND NOT isStack AND deletedAt IS NULL", [id.as_bytes()], |row| row.get::<_, Option<i64>>(0)).optional()?.ok_or(PersistenceError::ItemUnavailable)?;
        let hash = file_paths_fingerprint(&[&file.path], "public.file-url");
        db.execute("UPDATE item SET bookmark=?1, lastKnownPath=?2, title=CASE WHEN isRenamed THEN title ELSE ?3 END,
            searchText=?2, health='ok', extractedAt=NULL, recognizedText=NULL, recognizedAt=NULL,
            contentHash=CASE WHEN contentHash IS NOT NULL THEN ?4 END WHERE id=?5",
            params![file.bookmark, file.path, file.name, hash, id.as_bytes()])?;
        if let Some(parent) = parent {
            files::refresh_stack(&db, parent, false)?;
        }
        db.commit()?;
        (self.progress)(FileProgress::Committed);
        Ok(())
    }

    pub fn move_into_library(&self, id: Uuid) -> Result<(), PersistenceError> {
        self.convert(id, StorageMode::Moved)
    }

    pub fn convert_to_copy(&self, id: Uuid) -> Result<(), PersistenceError> {
        self.convert(id, StorageMode::Copy)
    }

    fn convert(&self, id: Uuid, storage: StorageMode) -> Result<(), PersistenceError> {
        let operation = self.writer.file_operation_guard()?;
        self.writer.recover_locked()?;
        let root = self.writer.root.canonicalize()?;
        let files = references(&self.writer.connection, id)?;
        let mut prepared = Vec::with_capacity(files.len());
        for (index, file) in files.iter().enumerate() {
            self.check(FileProgress::Preparing {
                index,
                total: files.len(),
            })?;
            let source =
                content::resolve_reference(file.bookmark.as_deref(), file.path.as_deref())?;
            prepared.push(content::prepare_with_progress(
                &source,
                &root,
                storage,
                &operation,
                self.progress,
            )?);
        }
        let db = self.writer.transaction()?;
        if references(&db, id)? != files {
            return Err(PersistenceError::ItemUnavailable);
        }
        let row = db.query_row("SELECT rowID FROM item WHERE id=?", [id.as_bytes()], |r| {
            r.get::<_, i64>(0)
        })?;
        files::detach_member(&db, row)?;
        let mut batch = content::Batch::new(&root);
        let moved = storage == StorageMode::Moved;
        let mode = if moved { "moved" } else { "copy" };
        let mut ids = Vec::with_capacity(files.len());
        for (file, copy) in files.iter().zip(&prepared) {
            batch.install(copy)?;
            ids.push(file.id);
            db.execute("UPDATE item SET storage=?1, blobHash=?2, byteSize=?3, originalPath=?4,
                health=NULL, bookmark=NULL, zone=CASE WHEN ?1='moved' THEN 'library' ELSE zone END WHERE id=?5",
                params![mode, copy.hash, copy.size, moved.then_some(&copy.path), file.id.as_bytes()])?;
        }
        db.execute("UPDATE item SET storage=?1, health=NULL, zone=CASE WHEN ?1='moved' THEN 'library' ELSE zone END,
            byteSize=(SELECT SUM(byteSize) FROM item WHERE parentRowID=?2) WHERE rowID=?2 AND isStack", params![mode,row])?;
        self.commit_files(db, batch, &prepared, &ids, storage)
    }
}
