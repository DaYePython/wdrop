use crate::{
    DatabaseWriter, PersistenceError, Representation, collections, content, representations::Entry,
    writer::timestamp,
};
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};
use uuid::Uuid;
use wdrop_domain::StorageMode;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ManagementAction {
    Pin,
    Delete,
    Restore,
    DeletePermanently,
    AddToCollection(Uuid),
    AddToNewCollection(String),
    RemoveFromCollection(Uuid),
    SetCategory(Option<String>),
    Rename(String),
    EditText(String),
    SetSensitive(bool),
}

impl DatabaseWriter {
    /// Return (top-level row ID, allocated bytes) in selection order for the
    /// reference groups that need Swift's large-file confirmation before pinning.
    pub fn pin_confirmation_sizes(
        &self,
        selected: &[(i64, Uuid)],
        threshold_bytes: i64,
    ) -> Result<Vec<(i64, i64)>, PersistenceError> {
        let groups = self.reference_snapshot(selected, &ManagementAction::Pin)?;
        // Before the first copy, blobs will be created on its parent's volume.
        let blobs = self.root.join("blobs");
        let library = if blobs.try_exists()? {
            blobs
        } else {
            self.root.join(".")
        };
        confirmation_sizes(&groups, threshold_bytes, |source| {
            same_volume(source, &library)
        })
    }

    /// Apply a management list selection atomically. Pass the row ID and UUID from
    /// the same displayed summary. Pinning here keeps file references as references.
    pub fn manage(
        &self,
        selected: &[(i64, Uuid)],
        action: ManagementAction,
    ) -> Result<(), PersistenceError> {
        self.manage_with_policy(selected, action, false)
    }

    /// Apply one conversion preference to all references entering the Library.
    pub fn manage_with_policy(
        &self,
        selected: &[(i64, Uuid)],
        action: ManagementAction,
        convert: bool,
    ) -> Result<(), PersistenceError> {
        let convert_ids = if convert {
            selected.iter().map(|&(id, _)| id).collect()
        } else {
            HashSet::new()
        };
        self.manage_with_copies(selected, action, &convert_ids)
    }

    /// Only selected roots in `convert_ids` request copies. Other roots still
    /// participate in the same pin or collection action and keep their references.
    pub fn manage_with_copies(
        &self,
        selected: &[(i64, Uuid)],
        action: ManagementAction,
        convert_ids: &HashSet<i64>,
    ) -> Result<(), PersistenceError> {
        if let ManagementAction::AddToNewCollection(name) = &action
            && name.trim().is_empty()
        {
            return Err(
                io::Error::new(io::ErrorKind::InvalidInput, "Enter a collection name.").into(),
            );
        }
        let copies = if !convert_ids.is_empty()
            && matches!(
                action,
                ManagementAction::Pin
                    | ManagementAction::AddToCollection(_)
                    | ManagementAction::AddToNewCollection(_)
            ) {
            let groups = self.reference_snapshot(selected, &action)?;
            let root = self.root.join(".").canonicalize()?;
            let mut files = Vec::new();
            for group in &groups {
                if convert_ids.contains(&group.root) {
                    files.push(group.prepare(&root)?);
                } else {
                    files.push(Vec::new());
                }
            }
            Some(StagedCopies { groups, files })
        } else {
            None
        };
        let db = self.transaction()?;
        let ids = selected_ids(&db, selected, &action)?;
        let mut batch = content::Batch::new(&self.root);
        if let Some(copies) = copies {
            copies.install(&db, &ids, &mut batch)?;
        }
        match action {
            ManagementAction::Pin => pin(&db, &ids)?,
            ManagementAction::AddToCollection(collection) => {
                pin(&db, &ids)?;
                collections::add_items(&db, &ids, collection)?;
            }
            ManagementAction::AddToNewCollection(name) => {
                let collection = collections::insert_collection(&db, name.trim())?;
                pin(&db, &ids)?;
                if collections::add_items(&db, &ids, collection)?.len() != ids.len() {
                    return Err(PersistenceError::ItemUnavailable);
                }
            }
            ManagementAction::RemoveFromCollection(collection) => {
                if collections::remove_items(&db, &ids, collection)? != ids.len() {
                    return Err(PersistenceError::ItemUnavailable);
                }
            }
            ManagementAction::Delete | ManagementAction::Restore => {
                let deleted_at =
                    (action == ManagementAction::Delete).then(|| timestamp(Utc::now()));
                let mut update = db.prepare(
                    "UPDATE item SET deletedAt = ?1 WHERE rowID = ?2 OR parentRowID = ?2",
                )?;
                for id in ids {
                    update.execute(params![deleted_at, id])?;
                }
            }
            ManagementAction::DeletePermanently => {
                // Foreign keys cascade to members, representations and collection links.
                let mut delete = db.prepare("DELETE FROM item WHERE rowID = ?")?;
                for id in ids {
                    delete.execute([id])?;
                }
            }
            ManagementAction::SetCategory(category) => {
                let now = timestamp(Utc::now());
                // A manual choice of no category also suppresses later automatic results.
                let mut update = db.prepare(
                    "UPDATE item SET category = ?1, categorySource = 'manual', classifiedAt = ?2,
                         categoryConfidence = NULL, categoryModel = NULL, categorySuggestion = NULL,
                         classificationRequest = NULL, classificationForcesRequest = 0
                     WHERE rowID = ?3 OR parentRowID = ?3",
                )?;
                for id in ids {
                    update.execute(params![category, now, id])?;
                }
            }
            ManagementAction::Rename(title) => {
                let [id] = ids.as_slice() else {
                    return Err(PersistenceError::ItemUnavailable);
                };
                let title = title.trim();
                if title.is_empty() {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, "Enter a name.").into());
                }
                db.execute(
                    "UPDATE item SET title = ?1, isRenamed = 1 WHERE rowID = ?2 AND title != ?1",
                    params![title, id],
                )?;
            }
            ManagementAction::EditText(text) => {
                let [id] = ids.as_slice() else {
                    return Err(PersistenceError::ItemUnavailable);
                };
                edit_text(&db, *id, &text)?;
            }
            ManagementAction::SetSensitive(sensitive) => {
                let mut update = db.prepare(
                    "UPDATE item SET isSensitive = ?1, sensitivityOverride = ?1 WHERE rowID = ?2",
                )?;
                for id in ids {
                    update.execute(params![sensitive, id])?;
                }
            }
        }
        db.commit()?;
        batch.finish();
        Ok(())
    }

    fn reference_snapshot(
        &self,
        selected: &[(i64, Uuid)],
        action: &ManagementAction,
    ) -> Result<Vec<ReferenceGroup>, PersistenceError> {
        // Release the read snapshot before walking directories or copying files.
        let snapshot = self.connection.unchecked_transaction()?;
        let ids = selected_ids(&snapshot, selected, action)?;
        let groups = reference_groups(&snapshot, &ids)?;
        snapshot.commit()?;
        Ok(groups)
    }
}

struct StagedCopies {
    groups: Vec<ReferenceGroup>,
    files: Vec<Vec<content::PreparedFile>>,
}

impl StagedCopies {
    fn install(
        self,
        db: &Connection,
        ids: &[i64],
        batch: &mut content::Batch<'_>,
    ) -> Result<(), PersistenceError> {
        // A concurrent writer may have pinned, regrouped, or relocated the files.
        if reference_groups(db, ids)? != self.groups {
            return Err(PersistenceError::ItemUnavailable);
        }
        for (group, prepared) in self.groups.iter().zip(self.files) {
            group.install(db, batch, prepared)?;
        }
        Ok(())
    }
}

#[derive(PartialEq)]
struct Reference {
    row_id: i64,
    id: [u8; 16],
    path: Option<String>,
    bookmark: Option<Vec<u8>>,
}

#[derive(PartialEq)]
struct ReferenceGroup {
    root: i64,
    files: Vec<Reference>,
}

fn reference_groups(db: &Connection, ids: &[i64]) -> Result<Vec<ReferenceGroup>, PersistenceError> {
    let mut query = db.prepare(
        "SELECT file.rowID, file.id, file.lastKnownPath, file.bookmark,
                file.storage = 'reference' AND file.blobHash IS NULL AND file.originalPath IS NULL
         FROM item root JOIN item file ON file.rowID = root.rowID OR file.parentRowID = root.rowID
         WHERE root.rowID = ? AND root.zone != 'library' AND root.storage = 'reference'
           AND NOT file.isStack ORDER BY file.rowID",
    )?;
    let mut groups = Vec::new();
    for &root in ids {
        let mut rows = query.query([root])?;
        let mut files = Vec::new();
        while let Some(row) = rows.next()? {
            if !row.get::<_, bool>(4)? {
                return Err(PersistenceError::ItemUnavailable);
            }
            files.push(Reference {
                row_id: row.get(0)?,
                id: row.get(1)?,
                path: row.get(2)?,
                bookmark: row.get(3)?,
            });
        }
        if !files.is_empty() {
            groups.push(ReferenceGroup { root, files });
        }
    }
    Ok(groups)
}

impl ReferenceGroup {
    // Swift keeps the whole stack as references when any one original is missing.
    fn sources(&self) -> Result<Vec<PathBuf>, PersistenceError> {
        let mut sources = Vec::with_capacity(self.files.len());
        for file in &self.files {
            match content::resolve_reference(file.bookmark.as_deref(), file.path.as_deref()) {
                Ok(source) => sources.push(source),
                Err(PersistenceError::ItemUnavailable) => return Ok(Vec::new()),
                Err(error) => return Err(error),
            }
        }
        Ok(sources)
    }

    fn prepare(&self, root: &Path) -> Result<Vec<content::PreparedFile>, PersistenceError> {
        self.sources()?
            .iter()
            .map(|source| content::prepare(source, root, StorageMode::Copy))
            .collect()
    }

    fn install(
        &self,
        db: &Connection,
        batch: &mut content::Batch<'_>,
        prepared: Vec<content::PreparedFile>,
    ) -> Result<(), PersistenceError> {
        if prepared.is_empty() {
            return Ok(());
        }
        let mut update = db.prepare_cached(
            "UPDATE item SET storage = 'copy', blobHash = ?, byteSize = ?, bookmark = NULL,
                 health = NULL WHERE rowID = ?",
        )?;
        for (file, copy) in self.files.iter().zip(prepared) {
            batch.install(&copy)?;
            update.execute(params![copy.hash, copy.size, file.row_id])?;
        }
        db.execute(
            "UPDATE item SET storage = 'copy', health = NULL, bookmark = NULL,
                 byteSize = (SELECT SUM(byteSize) FROM item WHERE parentRowID = ?1)
             WHERE rowID = ?1 AND isStack = 1",
            [self.root],
        )?;
        Ok(())
    }
}

fn confirmation_sizes(
    groups: &[ReferenceGroup],
    threshold: i64,
    on_library_volume: impl Fn(&Path) -> bool,
) -> Result<Vec<(i64, i64)>, PersistenceError> {
    let mut prompts = Vec::new();
    for group in groups {
        let paths = group.sources()?;
        if paths.iter().all(|source| on_library_volume(source)) {
            continue;
        }
        let mut bytes = 0_i64;
        for source in paths {
            bytes = bytes.saturating_add(allocated_size(&source)?);
        }
        if bytes > threshold {
            prompts.push((group.root, bytes));
        }
    }
    Ok(prompts)
}

// Swift counts the entries inside a directory, excluding the directory itself.
// Only descend into real directories so links inside a folder cannot form cycles.
fn allocated_size(source: &Path) -> io::Result<i64> {
    if !source.is_dir() {
        return Ok(allocated_bytes(source));
    }
    let mut pending = vec![source.to_owned()];
    let mut bytes = 0_i64;
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let path = entry.path();
            bytes = bytes.saturating_add(allocated_bytes(&path));
            if entry.file_type()?.is_dir() {
                pending.push(path);
            }
        }
    }
    Ok(bytes)
}

#[cfg(target_os = "macos")]
fn same_volume(source: &Path, library: &Path) -> bool {
    use objc2_foundation::{NSObject, NSURL, NSURLVolumeIdentifierKey};
    let volume = |path: &Path| {
        let url = NSURL::from_file_path(path)?;
        let mut value = None;
        // SAFETY: Foundation writes an object to the initialized out parameter.
        unsafe { url.getResourceValue_forKey_error(&mut value, NSURLVolumeIdentifierKey) }.ok()?;
        value?.downcast::<NSObject>().ok()
    };
    matches!((volume(source), volume(library)), (Some(a), Some(b)) if a == b)
}

#[cfg(target_os = "macos")]
fn allocated_bytes(path: &Path) -> i64 {
    use objc2_foundation::{NSNumber, NSURL, NSURLTotalFileAllocatedSizeKey};
    let Some(url) = NSURL::from_file_path(path) else {
        return 0;
    };
    let mut value = None;
    // SAFETY: The allocated size key returns an NSNumber, checked before use.
    unsafe { url.getResourceValue_forKey_error(&mut value, NSURLTotalFileAllocatedSizeKey) }
        .ok()
        .and(value)
        .and_then(|size| size.downcast::<NSNumber>().ok())
        .map_or(0, |size| size.as_i64())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn same_volume(source: &Path, library: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    matches!((source.metadata(), library.metadata()), (Ok(a), Ok(b)) if a.dev() == b.dev())
}

#[cfg(not(unix))]
fn same_volume(_source: &Path, _library: &Path) -> bool {
    false
}

#[cfg(not(target_os = "macos"))]
fn allocated_bytes(path: &Path) -> i64 {
    let Ok(metadata) = path.symlink_metadata() else {
        return 0;
    };
    #[cfg(unix)]
    let bytes = std::os::unix::fs::MetadataExt::blocks(&metadata).saturating_mul(512);
    #[cfg(not(unix))]
    let bytes = metadata.len();
    i64::try_from(bytes).unwrap_or(i64::MAX)
}

fn edit_text(db: &Connection, id: i64, text: &str) -> Result<(), PersistenceError> {
    let format = Representation::plain_text(text);
    let entry =
        Entry::new(std::slice::from_ref(&format)).ok_or(PersistenceError::ItemUnavailable)?;
    // Compare against the same full text the editor receives. An identical edit
    // must preserve other pasteboard formats and the fetched title of a link.
    let unchanged = db
        .query_row(
            "SELECT COALESCE((SELECT data FROM representation WHERE itemRowID = ?1 AND type = ?2
                          ORDER BY itemIndex, position LIMIT 1), CAST(searchText AS BLOB)) = ?3
         FROM item WHERE rowID = ?1 AND zone != 'shelf' AND kind IN ('text', 'link', 'color')
           AND storage = 'copy' AND blobHash IS NULL AND originalPath IS NULL
           AND isStack = 0 AND isPreviewOnly = 0",
            params![id, format.type_id, format.data],
            |row| row.get::<_, bool>(0),
        )
        .optional()?
        .ok_or(PersistenceError::ItemUnavailable)?;
    if unchanged {
        return Ok(());
    }
    db.execute(
        "UPDATE item SET kind = ?1, title = CASE WHEN isRenamed THEN title ELSE ?2 END,
             searchText = ?3, contentHash = ?4, isSensitive = COALESCE(sensitivityOverride, ?5),
             linkFetchedAt = NULL WHERE rowID = ?6",
        params![
            entry.kind,
            entry.title,
            entry.search,
            entry.hash,
            entry.sensitive,
            id
        ],
    )?;
    db.execute("DELETE FROM representation WHERE itemRowID = ?", [id])?;
    db.execute(
        "INSERT INTO representation (itemRowID, itemIndex, position, type, data)
         VALUES (?, 0, 0, ?, ?)",
        params![id, format.type_id, format.data],
    )?;
    Ok(())
}

fn pin(db: &Connection, ids: &[i64]) -> Result<(), PersistenceError> {
    let now = timestamp(Utc::now());
    let mut update = db.prepare(
        "UPDATE item SET zone = 'library',
             addedAt = CASE WHEN rowID = ?1 THEN COALESCE(addedAt, createdAt) ELSE addedAt END,
             createdAt = CASE WHEN rowID = ?1 THEN ?2 ELSE createdAt END
         WHERE (rowID = ?1 OR parentRowID = ?1) AND zone != 'library'",
    )?;
    for id in ids {
        update.execute(params![id, now])?;
    }
    Ok(())
}

// The immediate transaction keeps these identities and their scope stable until commit.
// Management shows top-level rows. A whole stack must be in the same scope as its parent.
fn selected_ids(
    db: &Connection,
    selected: &[(i64, Uuid)],
    action: &ManagementAction,
) -> Result<Vec<i64>, PersistenceError> {
    if selected.is_empty() {
        return Err(PersistenceError::ItemUnavailable);
    }
    if let ManagementAction::AddToCollection(collection)
    | ManagementAction::RemoveFromCollection(collection) = action
    {
        let exists: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM itemCollection WHERE id = ?)",
            [collection.as_bytes()],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(PersistenceError::CollectionUnavailable);
        }
    }
    let deleted = matches!(
        action,
        ManagementAction::Restore | ManagementAction::DeletePermanently
    );
    let library_only = deleted || matches!(action, ManagementAction::RemoveFromCollection(_));
    let deleting = matches!(
        action,
        ManagementAction::Delete | ManagementAction::DeletePermanently
    );
    let mut lookup = db.prepare(
        "SELECT root.storage = 'moved' OR root.originalPath IS NOT NULL OR EXISTS (
             SELECT 1 FROM item child WHERE child.parentRowID = root.rowID
               AND (child.storage = 'moved' OR child.originalPath IS NOT NULL))
         FROM item root
         WHERE root.rowID = ?1 AND root.id = ?2 AND root.parentRowID IS NULL
           AND (root.deletedAt IS NOT NULL) = ?3
           AND (root.zone = 'library' OR (NOT ?4 AND root.zone IN ('clipboard', 'shelf')))
           AND NOT EXISTS (
               SELECT 1 FROM item child WHERE child.parentRowID = root.rowID
                 AND (NOT root.isStack OR child.isStack OR child.zone != root.zone
                      OR (child.deletedAt IS NOT NULL) != ?3
                      OR EXISTS (SELECT 1 FROM item WHERE parentRowID = child.rowID)))",
    )?;
    let mut seen = HashSet::new();
    let mut ids = Vec::with_capacity(selected.len());
    for &(row_id, id) in selected {
        let moved = lookup
            .query_row(
                params![row_id, id.as_bytes(), deleted, library_only],
                |row| row.get::<_, bool>(0),
            )
            .optional()?
            .ok_or(PersistenceError::ItemUnavailable)?;
        if deleting && moved {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Management cannot delete moved files. Put the originals back first.",
            )
            .into());
        }
        if seen.insert(row_id) {
            ids.push(row_id);
        }
    }
    Ok(ids)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;
    use tempfile::tempdir;

    #[test]
    fn confirmation_counts_all_allocated_bytes_once_per_cross_volume_root() {
        let database = tempdir().unwrap();
        let writer = DatabaseWriter::open(&database.path().join("wdrop.sqlite")).unwrap();
        let source = tempdir().unwrap();
        let local = source.path().join("local");
        let folder = source.path().join("folder");
        let nested = folder.join("nested");
        let file = nested.join(".hidden");
        fs::create_dir_all(&nested).unwrap();
        fs::write(&local, b"local data").unwrap();
        fs::write(&file, b"folder data").unwrap();
        let save = |paths: &[PathBuf]| {
            let row_id = writer.save_clipboard_files(paths, None, None).unwrap();
            let id = writer
                .connection
                .query_row("SELECT id FROM item WHERE rowID = ?", [row_id], |row| {
                    row.get(0)
                })
                .unwrap();
            (row_id, Uuid::from_bytes(id))
        };
        let stack = save(&[local.clone(), folder.clone()]);
        let single = save(std::slice::from_ref(&file));
        let missing = save(&[file.clone(), source.path().join("absent")]);
        let same = save(std::slice::from_ref(&local));
        let library = save(std::slice::from_ref(&folder));
        writer.manage(&[library], ManagementAction::Pin).unwrap();
        let selected = [single, same, stack, stack, missing, library];
        let groups = writer
            .reference_snapshot(&selected, &ManagementAction::Pin)
            .unwrap();
        // Use real allocation metadata and simulate a second volume, as Swift's tests do.
        let on_library_volume = |path: &Path| path.file_name() == local.file_name();
        let bytes = |path: &Path| (path.metadata().unwrap().blocks() * 512) as i64;
        let stack_bytes = bytes(&local) + bytes(&nested) + bytes(&file);
        assert!(bytes(&file) > 0);
        assert_eq!(
            confirmation_sizes(&groups, 0, on_library_volume).unwrap(),
            [(single.0, bytes(&file)), (stack.0, stack_bytes)]
        );
        assert_eq!(
            confirmation_sizes(&groups, stack_bytes - 1, on_library_volume).unwrap(),
            [(stack.0, stack_bytes)]
        );
        assert!(
            confirmation_sizes(&groups, stack_bytes, on_library_volume)
                .unwrap()
                .is_empty()
        );
        assert!(!database.path().join("blobs").exists());
    }
}
