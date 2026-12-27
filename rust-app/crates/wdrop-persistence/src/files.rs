use crate::{
    DatabaseReader, DatabaseWriter, FileLifecycle, FileOperationGuard, FileProgress,
    PersistenceError, Representation, collections, content, lifecycle,
    representations::Entry,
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

    /// Atomically imports agent-provided files into the Shelf together with provenance,
    /// optional title override, grant/policy re-verification, and activity audit.
    /// If the grant is revoked or audit fails, both the transaction and new blobs roll back.
    #[allow(clippy::too_many_arguments)]
    pub fn agent_import_files(
        &self,
        paths: &[PathBuf],
        storage: StorageMode,
        source_app: &str,
        source_app_name: &str,
        title: Option<&str>,
        client_key: &str,
        client_name: &str,
        session_allowed: bool,
        cancelled: &dyn Fn() -> bool,
        verify: impl Fn(Option<&wdrop_domain::AgentClientAccess>) -> Result<(), PersistenceError>,
    ) -> Result<(Uuid, bool), PersistenceError> {
        if paths.is_empty() || storage == StorageMode::Moved {
            return Err(PersistenceError::AgentInvalidArgument);
        }
        let guard = self.file_operation_guard()?;
        if storage != StorageMode::Reference {
            self.recover_locked()?;
        }
        let root = self.root.canonicalize()?;
        let progress = |_: FileProgress| !cancelled();
        let mut prepared = Vec::with_capacity(paths.len());
        for path in paths {
            if cancelled() {
                return Err(PersistenceError::Cancelled);
            }
            prepared.push(content::prepare_with_progress(
                path, &root, storage, &guard, &progress,
            )?);
        }
        if cancelled() {
            return Err(PersistenceError::Cancelled);
        }

        let db = self.transaction()?;
        let initial_access =
            crate::agent::require_grant_with_access(&db, client_key, session_allowed)?;
        verify(initial_access.as_ref())?;

        let capture = Capture::new(Some(source_app), Some(source_app_name));
        let mut batch = content::Batch::new(&root);
        let now = timestamp(capture.at);
        let mode = match storage {
            StorageMode::Reference => "reference",
            StorageMode::Copy => "copy",
            StorageMode::Moved => unreachable!(),
        };
        let health = (storage == StorageMode::Reference).then_some("ok");
        let names: Vec<_> = prepared.iter().map(|file| file.name.as_str()).collect();
        let locations: Vec<_> = prepared.iter().map(|file| file.path.as_str()).collect();

        let parent = if prepared.len() > 1 {
            let kind = if prepared.iter().all(|file| file.kind == prepared[0].kind) {
                prepared[0].kind
            } else {
                "file"
            };
            let stack_title = names.join(", ");
            let stack_search = locations.join("\n");
            let bytes = prepared.iter().map(|file| file.size).sum::<i64>();
            db.execute(
                "INSERT INTO item (id, zone, storage, kind, title, searchText, isStack, sourceApp, sourceAppName,
                    byteSize, health, isSensitive, isPreviewOnly, createdAt, lastUsedAt, useCount, syncVersion)
                 VALUES (?1,'shelf',?2,?3,?4,?5,1,?6,?7,?8,?9,0,0,?10,?10,0,0)",
                params![
                    capture.id.as_bytes(),
                    mode,
                    kind,
                    stack_title,
                    stack_search,
                    source_app,
                    source_app_name,
                    bytes,
                    health,
                    now
                ],
            )?;
            Some(db.last_insert_rowid())
        } else {
            None
        };

        for file in &prepared {
            batch.install(file)?;
            let item_id = if parent.is_none() {
                capture.id
            } else {
                Uuid::new_v4()
            };
            db.execute(
                "INSERT INTO item (id,zone,storage,kind,title,searchText,sourceApp,sourceAppName,
                    byteSize,health,bookmark,lastKnownPath,blobHash,parentRowID,
                    isSensitive,isPreviewOnly,createdAt,lastUsedAt,useCount,syncVersion)
                 VALUES (?1,'shelf',?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,0,0,?14,?14,0,0)",
                params![
                    item_id.as_bytes(),
                    mode,
                    file.kind,
                    file.name,
                    file.path,
                    source_app,
                    source_app_name,
                    file.size,
                    health,
                    file.bookmark,
                    file.path,
                    file.hash,
                    parent,
                    now
                ],
            )?;
        }

        let root_row = parent.unwrap_or_else(|| db.last_insert_rowid());
        let mut sensitive = false;
        if let Some(title) = title.map(str::trim).filter(|t| !t.is_empty()) {
            let truncated: String = title.graphemes(true).take(200).collect();
            sensitive |= wdrop_domain::contains_sensitive_content(&truncated);
            db.execute(
                "UPDATE item SET title = ?, isRenamed = 1,
                    isSensitive = CASE WHEN ? THEN 1 ELSE isSensitive END
                 WHERE rowID = ?",
                params![truncated, sensitive, root_row],
            )?;
        }

        let occurred_at = crate::agent::now_seconds();
        crate::agent::insert_activity(
            &db,
            &wdrop_domain::AgentActivityRecord {
                row_id: None,
                client_key: client_key.into(),
                client_name: Some(client_name.into()),
                occurred_at,
                tool: "add_to_shelf".into(),
                outcome: "ok".into(),
                item_ids: vec![capture.id],
            },
        )?;
        crate::agent::prune_agent_activity(&db, occurred_at)?;

        if cancelled() {
            return Err(PersistenceError::Cancelled);
        }
        let latest_access =
            crate::agent::require_grant_with_access(&db, client_key, session_allowed)?;
        verify(latest_access.as_ref())?;

        db.commit()?;
        batch.finish();
        Ok((capture.id, sensitive))
    }
}

impl DatabaseReader {
    /// Drop Mode shows up to six destinations, with newer collections first on ties.
    pub fn drop_collections(&self) -> Result<Vec<(Uuid, String, String)>, PersistenceError> {
        let mut query = self.connection.prepare(
            "SELECT id, name, color FROM itemCollection ORDER BY lastUsedAt DESC, rowID DESC LIMIT 6",
        )?;
        let rows = query.query_map([], |row| {
            Ok((Uuid::from_bytes(row.get(0)?), row.get(1)?, row.get(2)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

struct ImportBatch<'a> {
    capture: Capture<'a>,
    files: &'a [CapturedFile],
    companion: Option<Entry<'a>>,
}

impl FileLifecycle<'_> {
    /// A drag can carry both file URLs and independent pasteboard items. Both
    /// belong to the same collection and commit under the same move journal.
    pub fn import_drop(
        &self,
        paths: &[PathBuf],
        formats: &[Representation],
        destination: (Zone, StorageMode, Option<Uuid>),
        source: (Option<&str>, Option<&str>),
        maximum_bytes: usize,
    ) -> Result<(i64, Uuid), PersistenceError> {
        let (zone, storage, collection) = destination;
        if zone == Zone::Clipboard || formats.iter().any(|f| f.type_id == "public.file-url") {
            return Err(PersistenceError::ItemUnavailable);
        }
        let zone = if collection.is_some() {
            Zone::Library
        } else {
            zone
        };
        let capture = Capture::new(source.0, source.1);
        let companion = if formats.is_empty() {
            None
        } else {
            Some(
                Entry::prepare(
                    formats.iter().map(std::borrow::Cow::Borrowed).collect(),
                    maximum_bytes,
                )
                .ok_or(PersistenceError::ItemUnavailable)?,
            )
        };
        if paths.is_empty() {
            let entry = companion.ok_or(PersistenceError::ItemUnavailable)?;
            let db = self.writer.transaction()?;
            let row = entry.insert(&db, zone, capture)?;
            if let Some(id) = collection {
                collections::add_items(&db, &[row], id)?;
            }
            self.check(FileProgress::Committing)?;
            db.commit()?;
            (self.progress)(FileProgress::Committed);
            return Ok((row, capture.id));
        }
        let batch = ImportBatch {
            capture,
            files: &[],
            companion,
        };
        let row = self
            .install_files(paths, zone, storage, collection, batch)?
            .ok_or(PersistenceError::ItemUnavailable)?;
        Ok((row, capture.id))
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
        self.install_files(
            paths,
            zone,
            storage,
            collection,
            ImportBatch {
                capture,
                files,
                companion: None,
            },
        )
    }

    fn install_files(
        &self,
        paths: &[PathBuf],
        zone: Zone,
        storage: StorageMode,
        collection: Option<Uuid>,
        input: ImportBatch<'_>,
    ) -> Result<Option<i64>, PersistenceError> {
        let ImportBatch {
            capture,
            files,
            companion,
        } = input;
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
        let snapshot = if zone == Zone::Clipboard {
            crate::lan::snapshot_files(self.writer, paths, capture)?
        } else {
            None
        };
        let Some(db) = capture.begin(self.writer)? else {
            return Ok(None);
        };
        let mut batch = content::Batch::new(&root);
        let locations: Vec<_> = prepared.iter().map(|file| file.path.as_str()).collect();
        let hash = (zone == Zone::Clipboard)
            .then(|| file_paths_fingerprint(&locations, "public.file-url"));
        if let Some(hash) = &hash
            && let Some(existing) = duplicate_files(&db, hash, &locations)?
        {
            capture.update_duplicate(&db, existing, false)?;
            crate::lan::captured(&db, existing, capture, snapshot.as_deref())?;
            crate::writer::set_external_processing_policy(
                &db,
                existing,
                capture.allow_external_processing,
            )?;
            db.commit()?;
            return Ok(Some(existing));
        }
        for file in &prepared {
            batch.install(file)?;
        }
        let (id, ids) = insert_prepared(
            &db,
            &prepared,
            zone,
            storage,
            capture,
            files,
            hash.as_deref(),
        )?;
        let mut roots = vec![id];
        if let Some(entry) = companion {
            roots.push(entry.insert(
                &db,
                zone,
                Capture {
                    id: Uuid::new_v4(),
                    ..capture
                },
            )?);
        }
        if let Some(collection) = collection {
            collections::add_items(&db, &roots, collection)?;
        }
        if zone == Zone::Clipboard {
            for &row in &roots {
                crate::lan::captured(&db, row, capture, snapshot.as_deref())?;
                crate::writer::set_external_processing_policy(
                    &db,
                    row,
                    capture.allow_external_processing,
                )?;
            }
        }
        self.commit_files(db, batch, &prepared, &ids, storage)?;
        Ok(Some(id))
    }
}

pub(crate) fn insert_prepared(
    db: &Connection,
    prepared: &[content::PreparedFile],
    zone: Zone,
    storage: StorageMode,
    capture: Capture<'_>,
    files: &[CapturedFile],
    hash: Option<&str>,
) -> Result<(i64, Vec<Uuid>), PersistenceError> {
    let now = timestamp(capture.at);
    let source_app = capture.source_app;
    let source_app_name = capture.source_app_name;
    let names: Vec<_> = prepared.iter().map(|file| file.name.as_str()).collect();
    let locations: Vec<_> = prepared.iter().map(|file| file.path.as_str()).collect();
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
        let bytes = (zone != Zone::Clipboard || storage == StorageMode::Copy)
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
        let path = (storage != StorageMode::Moved).then_some(&file.path);
        let original = (storage == StorageMode::Moved).then_some(&file.path);
        let bytes = (zone != Zone::Clipboard || storage == StorageMode::Copy).then_some(file.size);
        let fingerprint = hash.filter(|_| parent.is_none());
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
    Ok((id, ids))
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
    /// Resolve a file for in-process previews using the caller's read snapshot.
    /// A managed blob path must never be handed to an external viewer.
    pub fn preview_file_path(
        db: &rusqlite::Connection,
        root: &Path,
        row_id: i64,
    ) -> Result<PathBuf, PersistenceError> {
        let (hash, path, bookmark): (Option<String>, Option<String>, Option<Vec<u8>>) = db
            .query_row(
                "SELECT blobHash,lastKnownPath,bookmark FROM item WHERE rowID=?",
                [row_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
        match hash {
            Some(hash) => content::blob_path(root, &hash),
            None => content::resolve_reference(bookmark.as_deref(), path.as_deref()),
        }
    }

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
                let (directory, destination) = export_destination(outbox, &title)?;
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

pub(crate) fn export_destination(
    outbox: &Path,
    title: &str,
) -> Result<(tempfile::TempDir, PathBuf), PersistenceError> {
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
    Ok((directory, destination))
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
            "UPDATE item SET searchText = ?, recognizedText = NULLIF(?, '') WHERE rowID = ?",
            params![search, recognized, parent],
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

#[cfg(test)]
mod drop_tests {
    use super::*;

    #[test]
    fn drop_targets_include_the_six_most_recent_collections_and_promote_a_used_one() {
        let sandbox = tempfile::tempdir().unwrap();
        let db = sandbox.path().join("store/wdrop.sqlite");
        let writer = DatabaseWriter::open(&db).unwrap();
        let first = writer.create_collection("Archive").unwrap();
        for number in 1..=6 {
            writer
                .create_collection(&format!("Folder {number}"))
                .unwrap();
        }
        let reader = DatabaseReader::open(&db).unwrap();
        let recent = reader.drop_collections().unwrap();
        assert_eq!(recent.len(), 6);
        assert!(recent.iter().all(|(id, _, _)| *id != first));
        // Collection timestamps have millisecond precision.
        std::thread::sleep(std::time::Duration::from_millis(3));
        writer
            .file_lifecycle()
            .import_drop(
                &[],
                &[Representation::plain_text("Note")],
                (Zone::Library, StorageMode::Copy, Some(first)),
                (None, None),
                1024,
            )
            .unwrap();
        let recent = reader.drop_collections().unwrap();
        assert_eq!(recent[0].0, first);
        assert_eq!(recent[0].1, "Archive");
    }

    #[test]
    fn finder_drop_keeps_source_identity_on_stack_and_members() {
        let sandbox = tempfile::tempdir().unwrap();
        let db = sandbox.path().join("store/wdrop.sqlite");
        let writer = DatabaseWriter::open(&db).unwrap();
        let paths = ["one.txt", "two.txt"].map(|name| sandbox.path().join(name));
        for path in &paths {
            fs::write(path, b"fixture").unwrap();
        }
        let (row, _) = writer
            .file_lifecycle()
            .import_drop(
                &paths,
                &[],
                (Zone::Shelf, StorageMode::Reference, None),
                (Some("com.apple.finder"), Some("Finder")),
                usize::MAX,
            )
            .unwrap();
        let reader = DatabaseReader::open(&db).unwrap();
        let mut stack = reader.recent_items("shelf", 10).unwrap();
        stack.extend(reader.stack_members(row).unwrap());
        assert_eq!(stack.len(), 3);
        for item in stack {
            assert_eq!(item.source_app.as_deref(), Some("com.apple.finder"));
            assert_eq!(item.source_app_name.as_deref(), Some("Finder"));
        }
        assert_eq!(
            reader.file_paths(row).unwrap(),
            paths.map(|p| p.canonicalize().unwrap())
        );
    }

    #[test]
    fn cancelling_a_cut_restores_the_original_and_rolls_back_the_collection() {
        let sandbox = tempfile::tempdir().unwrap();
        let db = sandbox.path().join("store/wdrop.sqlite");
        let writer = DatabaseWriter::open(&db).unwrap();
        let collection = writer.create_collection("Documents").unwrap();
        let path = sandbox.path().join("one.txt");
        fs::write(&path, b"fixture").unwrap();
        let result = writer
            .file_lifecycle()
            .with_progress(&|event| !matches!(event, FileProgress::Moved { completed: 1, .. }))
            .import_drop(
                std::slice::from_ref(&path),
                &[],
                (Zone::Shelf, StorageMode::Moved, Some(collection)),
                (None, None),
                usize::MAX,
            );
        assert!(matches!(result, Err(PersistenceError::Cancelled)));
        assert_eq!(fs::read(&path).unwrap(), b"fixture");
        let reader = DatabaseReader::open(&db).unwrap();
        assert!(reader.recent_items("library", 10).unwrap().is_empty());
        assert!(reader.recent_items("shelf", 10).unwrap().is_empty());
    }
}
