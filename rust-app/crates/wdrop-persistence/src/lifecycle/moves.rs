use super::{
    FileLifecycle, FileMoveRecovery, FileProgress, ensure_directory, metadata, move_available,
    rename_exclusive, require_volume, restore_parent,
};
use crate::{
    DatabaseWriter, PersistenceError,
    content::{self, Batch, PreparedFile},
};
use rusqlite::{Connection, Transaction, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;
use wdrop_domain::StorageMode;

/// A unique same-volume original becomes the blob. Every other original stays
/// on its own volume under a private name until the entire stack commits.
#[derive(Serialize, Deserialize)]
struct Original {
    item: Uuid,
    path: PathBuf,
    hash: String,
    holding: Option<Uuid>,
}

impl Original {
    fn saved_path(&self, root: &Path) -> Result<PathBuf, PersistenceError> {
        if let Some(id) = self.holding {
            let name = self
                .path
                .file_name()
                .ok_or(PersistenceError::ItemUnavailable)?;
            return Ok(self
                .path
                .with_file_name(format!(".wdrop-move-{id}"))
                .join(name));
        }
        content::blob_path(root, &self.hash)
    }
}

struct Journal {
    marker: PathBuf,
    originals: Vec<Original>,
}

impl Journal {
    fn start(root: &Path, files: &[PreparedFile], ids: &[Uuid]) -> Result<Self, PersistenceError> {
        let mut seen = HashSet::new();
        let mut originals = Vec::with_capacity(files.len());
        for (file, &item) in files.iter().zip(ids) {
            let path = PathBuf::from(&file.path);
            if files.iter().any(|other| {
                !std::ptr::eq(other, file) && Path::new(&other.path).starts_with(&path)
            }) {
                return Err(PersistenceError::ItemUnavailable);
            }
            let hash = file.hash.clone().ok_or(PersistenceError::ItemUnavailable)?;
            let blob = content::blob_path(root, &hash)?;
            let duplicate = !seen.insert(hash.clone()) || blob.try_exists()?;
            originals.push(Original {
                item,
                path,
                hash,
                holding: duplicate.then(Uuid::new_v4),
            });
        }
        let pending = root.join("blobs/.pending-moves");
        ensure_directory(&pending)?;
        let marker = pending.join(format!("{}.json", Uuid::new_v4()));
        let mut temporary = tempfile::Builder::new()
            .prefix(".writing-")
            .tempfile_in(&pending)?;
        serde_json::to_writer(&mut temporary, &originals)?;
        temporary.as_file().sync_all()?;
        temporary
            .persist_noclobber(&marker)
            .map_err(|error| error.error)?;
        crate::lifecycle::sync_directory(&pending)?;
        Ok(Self { marker, originals })
    }

    fn take(&self, lifecycle: &FileLifecycle<'_>) -> Result<(), PersistenceError> {
        let root = &lifecycle.writer.root;
        for (index, original) in self.originals.iter().enumerate() {
            require_volume(&original.path)?;
            let saved = original.saved_path(root)?;
            let parent = saved.parent().ok_or(PersistenceError::ItemUnavailable)?;
            if original.holding.is_some() {
                let blob = content::blob_path(root, &original.hash)?;
                if content::hash_with_progress(&blob, lifecycle.progress)?.0 != original.hash {
                    return Err(PersistenceError::ItemUnavailable);
                }
                fs::create_dir(parent)?;
            } else {
                ensure_directory(parent)?;
            }
            rename_exclusive(&original.path, &saved)?;
            if content::hash_with_progress(&saved, lifecycle.progress)?.0 != original.hash {
                return Err(PersistenceError::ItemUnavailable);
            }
            lifecycle.check(FileProgress::Moved {
                completed: index + 1,
                total: self.originals.len(),
            })?;
        }
        Ok(())
    }

    fn settle(
        &self,
        writer: &DatabaseWriter,
        committed: bool,
        report: &mut FileMoveRecovery,
    ) -> Result<(), PersistenceError> {
        // A missing saved entry means its rename has not run or was already
        // reversed. Never infer this from a possibly reoccupied original name.
        let mut failure = None;
        for original in self.originals.iter().rev() {
            if let Err(error) = settle_original(writer, original, committed, report) {
                failure = Some(error);
            }
        }
        if let Some(error) = failure {
            return Err(error);
        }
        fs::remove_file(&self.marker)?;
        Ok(())
    }
}

fn settle_original(
    writer: &DatabaseWriter,
    original: &Original,
    committed: bool,
    report: &mut FileMoveRecovery,
) -> Result<(), PersistenceError> {
    let root = &writer.root;
    let saved = original.saved_path(root)?;
    if original.holding.is_some() {
        require_volume(&saved)?;
        super::directory(saved.parent().unwrap())?;
    }
    if committed {
        let blob = content::blob_path(root, &original.hash)?;
        if !blob.try_exists()? {
            return Err(PersistenceError::ItemUnavailable);
        }
        if original.holding.is_some() && metadata(&saved)?.is_some() {
            (writer.trash)(&saved)?;
            report.trashed += 1;
        }
        report.committed += 1;
    } else if metadata(&saved)?.is_some() {
        restore_parent(root, &original.path)?;
        report
            .restored
            .push(move_available(&saved, &original.path)?);
    }
    if original.holding.is_some() {
        let _ = fs::remove_dir(saved.parent().unwrap());
    }
    Ok(())
}

pub(super) fn recover(
    writer: &DatabaseWriter,
    db: &Connection,
    marker: &Path,
    report: &mut FileMoveRecovery,
) -> Result<(), PersistenceError> {
    let originals: Vec<Original> = serde_json::from_reader(fs::File::open(marker)?)?;
    let mut committed = false;
    for original in &originals {
        // A shared hash alone says nothing about whether *this* batch committed.
        if db.query_row(
            "SELECT EXISTS(SELECT 1 FROM item WHERE id=? AND storage='moved' AND blobHash=?)",
            params![original.item.as_bytes(), original.hash],
            |row| row.get::<_, bool>(0),
        )? {
            committed = true;
            break;
        }
    }
    Journal {
        marker: marker.to_owned(),
        originals,
    }
    .settle(writer, committed, report)
}

impl FileLifecycle<'_> {
    pub(crate) fn commit_files(
        &self,
        db: Transaction<'_>,
        batch: Batch<'_>,
        files: &[PreparedFile],
        ids: &[Uuid],
        storage: StorageMode,
    ) -> Result<(), PersistenceError> {
        let journal = if storage == StorageMode::Moved {
            Some(Journal::start(&self.writer.root, files, ids)?)
        } else {
            None
        };
        let result = journal
            .as_ref()
            .map_or(Ok(()), |journal| journal.take(self))
            .and_then(|()| self.check(FileProgress::Committing));
        if let Err(error) = result {
            if let Some(journal) = journal {
                journal.settle(self.writer, false, &mut FileMoveRecovery::default())?;
            }
            return Err(error);
        }
        // SQLite releases its writer lock on COMMIT. A second writer may now
        // use installed copies, so leave them for locked cleanup on commit error.
        batch.finish();
        if let Err(error) = db.commit() {
            self.writer.recover_locked()?;
            return Err(error.into());
        }
        (self.progress)(FileProgress::Committed);
        if journal.is_some() {
            // Committed rows are final. A failed Trash operation retains the
            // journal for retry without inviting the caller to insert twice.
            let _ = self.writer.recover_locked();
        }
        Ok(())
    }
}
