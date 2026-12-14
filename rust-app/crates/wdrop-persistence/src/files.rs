use crate::{
    DatabaseReader, DatabaseWriter, FileLifecycle, FileOperationGuard, FileProgress,
    PersistenceError, collections, content, lifecycle,
    writer::{CREATED_AT_SECONDS, Capture, timestamp},
};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    fs,
    path::{Path, PathBuf},
};
use unicode_segmentation::UnicodeSegmentation;
use uuid::Uuid;
use wdrop_domain::{StorageMode, Zone, file_paths_fingerprint};

#[derive(serde::Deserialize, serde::Serialize)]
pub(crate) struct CapturedFile {
    pub id: Uuid,
    pub bookmark: Option<Vec<u8>>,
}

impl DatabaseWriter {
    pub fn import_files(
        &self,
        paths: &[PathBuf],
        zone: Zone,
        storage: StorageMode,
        collection: Option<Uuid>,
    ) -> Result<i64, PersistenceError> {
        self.file_lifecycle()
            .import_files(paths, zone, storage, collection)
    }

    pub fn save_clipboard_files(
        &self,
        paths: &[PathBuf],
        source_app: Option<&str>,
        source_app_name: Option<&str>,
    ) -> Result<i64, PersistenceError> {
        self.store_files(
            paths,
            Zone::Clipboard,
            StorageMode::Reference,
            None,
            Capture::new(source_app, source_app_name),
            &[],
        )?
        .ok_or(PersistenceError::ItemUnavailable)
    }

    pub(crate) fn store_files(
        &self,
        paths: &[PathBuf],
        zone: Zone,
        storage: StorageMode,
        collection: Option<Uuid>,
        capture: Capture<'_>,
        files: &[CapturedFile],
    ) -> Result<Option<i64>, PersistenceError> {
        self.file_lifecycle()
            .store_files(paths, zone, storage, collection, capture, files)
    }
}

impl FileLifecycle<'_> {
    pub(crate) fn store_files(
        &self,
        paths: &[PathBuf],
        zone: Zone,
        storage: StorageMode,
        collection: Option<Uuid>,
        capture: Capture<'_>,
        files: &[CapturedFile],
    ) -> Result<Option<i64>, PersistenceError> {
        let zone = if storage == StorageMode::Moved || collection.is_some() {
            Zone::Library
        } else {
            zone
        };
        if paths.is_empty() || (zone == Zone::Clipboard && storage != StorageMode::Reference) {
            return Err(PersistenceError::ItemUnavailable);
        }
        let _operation = self.writer.file_operation_guard()?;
        if storage != StorageMode::Reference {
            self.writer.recover_locked()?;
        }
        let root = self.writer.root.canonicalize()?;
        let prepared = paths
            .iter()
            .enumerate()
            .map(|(index, path)| {
                self.check(FileProgress::Preparing {
                    index,
                    total: paths.len(),
                })?;
                match zone {
                    Zone::Clipboard => content::clipboard_reference(
                        path,
                        files.get(index).and_then(|file| file.bookmark.clone()),
                    ),
                    Zone::Shelf | Zone::Library => content::prepare_with_progress(
                        path,
                        &root,
                        storage,
                        &_operation,
                        self.progress,
                    ),
                }
            })
            .collect::<Result<Vec<_>, _>>()?;
        let Some(db) = capture.begin(self.writer)? else {
            return Ok(None);
        };
        let mut batch = content::Batch::new(&root);
        let now = timestamp(capture.at);
        let source_app = capture.source_app;
        let source_app_name = capture.source_app_name;
        let names: Vec<_> = prepared.iter().map(|file| file.name.as_str()).collect();
        let locations: Vec<_> = prepared.iter().map(|file| file.path.as_str()).collect();
        let hash = (zone == Zone::Clipboard)
            .then(|| file_paths_fingerprint(&locations, "public.file-url"));
        if let Some(hash) = &hash
            && let Some(existing) = duplicate_files(&db, hash, &locations)?
        {
            capture.update_duplicate(&db, existing, false)?;
            db.commit()?;
            return Ok(Some(existing));
        }
        let mode = match storage {
            StorageMode::Reference => "reference",
            StorageMode::Copy => "copy",
            StorageMode::Moved => "moved",
        };
        let health = (storage == StorageMode::Reference).then_some("ok");
        let parent = if prepared.len() > 1 {
            let kind = if prepared.iter().all(|file| file.kind == prepared[0].kind) {
                prepared[0].kind
            } else {
                "file"
            };
            let mut title = names.join(", ");
            let mut search = locations.join("\n");
            if zone == Zone::Clipboard {
                title = title.graphemes(true).take(200).collect();
                search = search.graphemes(true).take(100_000).collect();
            }
            let bytes = (zone != Zone::Clipboard)
                .then(|| prepared.iter().map(|file| file.size).sum::<i64>());
            db.execute("INSERT INTO item (id, zone, storage, kind, title, searchText, isStack, sourceApp, sourceAppName, contentHash,
                        byteSize, health, isSensitive, isPreviewOnly, createdAt, lastUsedAt, useCount, syncVersion)
                        VALUES (?1,?2,?3,?4,?5,?6,1,?7,?8,?9,?10,?11,0,0,?12,?12,0,0)",
                params![capture.id.as_bytes(),zone.as_db_value(),mode,kind,title,search,source_app,source_app_name,hash,bytes,health,now])?;
            Some(db.last_insert_rowid())
        } else {
            None
        };
        let mut ids = Vec::with_capacity(prepared.len());
        for (index, file) in prepared.iter().enumerate() {
            batch.install(file)?;
            let path = (storage != StorageMode::Moved).then_some(&file.path);
            let original = (storage == StorageMode::Moved).then_some(&file.path);
            let bytes = (zone != Zone::Clipboard).then_some(file.size);
            let fingerprint = hash.as_deref().filter(|_| parent.is_none());
            let item_id = if parent.is_none() {
                capture.id
            } else {
                files
                    .get(index)
                    .map_or_else(Uuid::new_v4, |member| member.id)
            };
            ids.push(item_id);
            db.execute("INSERT INTO item (id,zone,storage,kind,title,searchText,sourceApp,sourceAppName,contentHash,
                        byteSize,health,bookmark,lastKnownPath,blobHash,originalPath,parentRowID,
                        isSensitive,isPreviewOnly,createdAt,lastUsedAt,useCount,syncVersion)
                        VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,0,0,?17,?17,0,0)",
                params![item_id.as_bytes(),zone.as_db_value(),mode,file.kind,file.name,file.path,source_app,
                    source_app_name,fingerprint,bytes,health,file.bookmark,path,file.hash,original,parent,now])?;
        }
        let id = parent.unwrap_or_else(|| db.last_insert_rowid());
        if let Some(collection) = collection {
            collections::add_items(&db, &[id], collection)?;
        }
        self.commit_files(db, batch, &prepared, &ids, storage)?;
        Ok(Some(id))
    }
}

fn duplicate_files(
    db: &Connection,
    hash: &str,
    paths: &[&str],
) -> Result<Option<i64>, PersistenceError> {
    let mut candidates = db.prepare(&format!("SELECT rowID, isStack FROM item WHERE contentHash = ? AND zone = 'clipboard' AND storage = 'reference' AND parentRowID IS NULL AND deletedAt IS NULL ORDER BY {CREATED_AT_SECONDS} DESC, rowID DESC"))?;
    let mut files = db.prepare("SELECT lastKnownPath, zone = 'clipboard' AND storage = 'reference' AND deletedAt IS NULL FROM item WHERE CASE WHEN ?1 THEN parentRowID ELSE rowID END = ?2 ORDER BY rowID")?;
    for row in candidates.query_map([hash], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?))
    })? {
        let (id, stack) = row?;
        let existing = files
            .query_map(params![stack, id], |row| {
                Ok((row.get::<_, Option<String>>(0)?, row.get::<_, bool>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if existing.len() == paths.len()
            && existing
                .iter()
                .zip(paths)
                .all(|((location, active), path)| *active && location.as_deref() == Some(*path))
        {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

impl DatabaseReader {
    /// Return user-facing URLs in original stack order, never the source blobs.
    pub fn file_paths(&self, row_id: i64) -> Result<Vec<PathBuf>, PersistenceError> {
        let root = self
            .connection
            .path()
            .and_then(|path| Path::new(path).parent())
            .ok_or(PersistenceError::ItemUnavailable)?;
        let _guard = FileOperationGuard::acquire(root)?;
        let mut exports = Vec::new();
        let paths = self.file_paths_into(row_id, &root.join("outbox"), &mut exports)?;
        for directory in exports {
            let _ = directory.keep();
        }
        Ok(paths)
    }

    pub(crate) fn file_paths_into(
        &self,
        row_id: i64,
        outbox: &Path,
        exports: &mut Vec<tempfile::TempDir>,
    ) -> Result<Vec<PathBuf>, PersistenceError> {
        let root = self
            .connection
            .path()
            .and_then(|path| Path::new(path).parent())
            .ok_or(PersistenceError::ItemUnavailable)?;
        let mut files = self.connection.prepare(
            "SELECT f.storage, f.lastKnownPath, f.bookmark, f.blobHash, f.title, f.isRenamed, f.originalPath
             FROM item parent JOIN item f ON (parent.isStack AND f.parentRowID = parent.rowID)
             OR (NOT parent.isStack AND f.rowID = parent.rowID)
             WHERE parent.rowID = ? AND parent.deletedAt IS NULL AND f.deletedAt IS NULL ORDER BY f.rowID")?;
        let mut rows = files.query([row_id])?;
        let mut paths = Vec::new();
        let mut created = Vec::new();
        while let Some(row) = rows.next()? {
            let storage: String = row.get(0)?;
            let last_path: Option<String> = row.get(1)?;
            if storage == "reference" {
                let bookmark: Option<Vec<u8>> = row.get(2)?;
                let resolved =
                    content::resolve_reference(bookmark.as_deref(), last_path.as_deref())?;
                paths.push(resolved);
            } else {
                let hash = row
                    .get::<_, Option<String>>(3)?
                    .ok_or(PersistenceError::ItemUnavailable)?;
                let mut title: String = row.get(4)?;
                let original: Option<String> = row.get(6)?;
                if row.get::<_, bool>(5)?
                    && let Some(path) = original.or(last_path)
                    && let Some(extension) = Path::new(&path).extension().and_then(|v| v.to_str())
                    && !extension.is_empty()
                    && !title
                        .to_lowercase()
                        .ends_with(&format!(".{}", extension.to_lowercase()))
                {
                    title.push('.');
                    title.push_str(extension);
                }
                let blob = content::blob_path(root, &hash)?;
                lifecycle::require_volume(outbox)?;
                if !lifecycle::directory(outbox)? {
                    fs::create_dir_all(outbox)?;
                }
                let directory = tempfile::Builder::new()
                    .prefix("")
                    .rand_bytes(24)
                    .tempdir_in(outbox)?;
                let title = title.replace('/', "-");
                let name = match title.trim() {
                    "" | "." | ".." => "Item",
                    name => name,
                };
                let destination = directory.path().join(name);
                content::copy(&blob, &destination)?;
                created.push(directory);
                paths.push(destination);
            }
        }
        if paths.is_empty() {
            return Err(PersistenceError::ItemUnavailable);
        }
        exports.extend(created);
        Ok(paths)
    }
}

/// Selecting a stack includes its children, even when a child came first.
pub(crate) fn selection_roots(db: &Connection, ids: &[i64]) -> Result<Vec<i64>, PersistenceError> {
    let selected: std::collections::HashSet<_> = ids.iter().copied().collect();
    let mut roots = Vec::new();
    let mut lookup = db.prepare_cached("SELECT parentRowID FROM item WHERE rowID = ?")?;
    for &id in ids {
        let parent = lookup
            .query_row([id], |row| row.get::<_, Option<i64>>(0))
            .optional()?
            .flatten();
        if !parent.is_some_and(|row| selected.contains(&row)) {
            roots.push(id);
        }
    }
    Ok(roots)
}

pub(crate) fn detach_member(db: &Connection, id: i64) -> Result<(), PersistenceError> {
    let Some(parent) = db.query_row(
        "SELECT parentRowID FROM item WHERE rowID = ? AND parentRowID IS NOT NULL AND deletedAt IS NULL",
        [id], |row| row.get::<_,i64>(0),
    ).optional()? else { return Ok(()) };
    db.execute(
        "INSERT OR IGNORE INTO collectionItem (collectionRowID, itemRowID, addedAt)
         SELECT collectionRowID, ?, addedAt FROM collectionItem WHERE itemRowID = ?",
        params![id, parent],
    )?;
    let path: Option<String> = db.query_row(
        "SELECT CASE WHEN storage = 'reference' THEN lastKnownPath END FROM item WHERE rowID=?",
        [id],
        |row| row.get(0),
    )?;
    let hash = path.map(|path| file_paths_fingerprint(&[&path], "public.file-url"));
    db.execute(
        "UPDATE item SET parentRowID = NULL, contentHash = COALESCE(?1, item.contentHash),
         addedAt = CASE WHEN parent.createdAt > item.createdAt THEN COALESCE(item.addedAt, item.createdAt) ELSE item.addedAt END,
         createdAt = MAX(item.createdAt, parent.createdAt), lastUsedAt = MAX(item.lastUsedAt, parent.lastUsedAt)
         FROM item AS parent WHERE item.rowID = ?2 AND parent.rowID = ?3",
        params![hash,id,parent],
    )?;
    refresh_stack(db, parent, false)
}

pub(crate) fn migrate_stack_search(db: &Connection) -> Result<(), PersistenceError> {
    let mut query = db.prepare("SELECT DISTINCT parentRowID FROM item WHERE parentRowID IN (SELECT rowID FROM item WHERE isStack = 1)")?;
    let parents = query
        .query_map([], |row| row.get::<_, i64>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for parent in parents {
        refresh_stack(db, parent, true)?;
    }
    Ok(())
}

pub(crate) fn refresh_stack(
    db: &Connection,
    parent: i64,
    search_only: bool,
) -> Result<(), PersistenceError> {
    let mut members = db.prepare_cached(
        "SELECT title, lastKnownPath, originalPath, searchText, recognizedText, byteSize, kind, health
         FROM item WHERE parentRowID=? ORDER BY rowID"
    )?;
    let mut rows = members.query([parent])?;
    let mut titles = Vec::new();
    let mut paths = Vec::new();
    let mut names = Vec::new();
    let mut excerpts = String::new();
    let mut recognized = String::new();
    let mut size = 0;
    let mut kind = None;
    let mut health = "ok";
    while let Some(row) = rows.next()? {
        let title: String = row.get(0)?;
        let path: Option<String> = row.get(1)?;
        let original: Option<String> = row.get(2)?;
        let content: String = row.get(3)?;
        let member_kind: String = row.get(6)?;
        names.push(title.clone());
        titles.push(title);
        names.extend(path.clone().or(original));
        paths.extend(path);
        if let Some((_, excerpt)) = content.split_once('\n') {
            append_text(&mut excerpts, excerpt);
        }
        if let Some(ocr) = row.get::<_, Option<String>>(4)? {
            append_text(&mut recognized, &ocr);
        }
        size += row.get::<_, Option<i64>>(5)?.unwrap_or(0);
        kind = Some(
            if kind.as_ref().is_some_and(|known| known != &member_kind) {
                "file".to_owned()
            } else {
                member_kind
            },
        );
        match row.get::<_, Option<String>>(7)?.as_deref() {
            Some("missing") => health = "missing",
            Some("unavailable") if health == "ok" => health = "unavailable",
            _ => {}
        }
    }
    if titles.is_empty() {
        db.execute("DELETE FROM item WHERE rowID = ? AND isStack = 1", [parent])?;
        return Ok(());
    }
    names.push(excerpts);
    names.retain(|name| !name.is_empty());
    let search = names.join("\n");
    if search_only {
        db.execute(
            "UPDATE item SET searchText = ? WHERE rowID = ?",
            params![search, parent],
        )?;
        return Ok(());
    }
    let hash = (paths.len() == titles.len()).then(|| {
        file_paths_fingerprint(
            &paths.iter().map(String::as_str).collect::<Vec<_>>(),
            "public.file-url",
        )
    });
    db.execute(
        "UPDATE item SET title = CASE WHEN isRenamed THEN title ELSE ? END, searchText = ?,
         recognizedText = NULLIF(?, ''), byteSize = ?, kind = ?,
         contentHash = CASE WHEN contentHash IS NOT NULL THEN ? END,
         health = CASE WHEN storage = 'reference' THEN ? ELSE health END
         WHERE rowID = ? AND isStack = 1",
        params![
            titles.join(", "),
            search,
            recognized,
            size,
            kind,
            hash,
            health,
            parent
        ],
    )?;
    Ok(())
}

fn append_text(output: &mut String, value: &str) {
    let remaining = 100_000usize.saturating_sub(output.graphemes(true).count());
    if remaining == 0 || value.is_empty() {
        return;
    }
    let separator = !output.is_empty();
    if separator {
        output.push('\n');
    }
    output.extend(
        value
            .graphemes(true)
            .take(remaining - usize::from(separator)),
    );
}
