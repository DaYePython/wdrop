use super::{
    FileLifecycle, FileProgress, ensure_directory, metadata, rename_exclusive, require_volume,
    restore_parent,
};
use crate::{DatabaseWriter, PersistenceError, content};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use uuid::Uuid;

impl DatabaseWriter {
    pub fn put_back(&self, id: Uuid) -> Result<Vec<PathBuf>, PersistenceError> {
        self.file_lifecycle().put_back(id)
    }
}

/// Record the exact published inode before making it visible. Recovery must
/// never trash a replacement somebody else put at the same path.
#[derive(Serialize, Deserialize)]
struct Output {
    item: Uuid,
    path: PathBuf,
    inode: u64,
}

#[cfg(unix)]
fn inode(path: &Path) -> io::Result<u64> {
    use std::os::unix::fs::MetadataExt;
    Ok(fs::metadata(path)?.ino())
}

#[cfg(windows)]
fn inode(path: &Path) -> io::Result<u64> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let file = fs::File::open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(|error| io::Error::other(error.to_string()))?;
    Ok((u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow))
}

#[cfg(not(any(unix, windows)))]
fn inode(_: &Path) -> io::Result<u64> {
    Ok(0)
}

pub(super) fn recover(
    writer: &DatabaseWriter,
    db: &Connection,
    marker: &Path,
) -> Result<(), PersistenceError> {
    let output: Output = serde_json::from_reader(fs::File::open(marker)?)?;
    let pending = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM item WHERE id = ? AND storage='moved')",
        [output.item.as_bytes()],
        |row| row.get::<_, bool>(0),
    )?;
    if pending {
        require_volume(&output.path)?;
        if metadata(&output.path)?.is_some()
            && output.inode != 0
            && inode(&output.path)? == output.inode
        {
            (writer.trash)(&output.path)?;
        }
    }
    fs::remove_file(marker)?;
    Ok(())
}

impl FileLifecycle<'_> {
    pub fn put_back(&self, id: Uuid) -> Result<Vec<PathBuf>, PersistenceError> {
        let _operation = self.writer.file_operation_guard()?;
        self.writer.recover_locked()?;
        let db = self.writer.transaction()?;
        let files = db.prepare(
            "SELECT f.blobHash, f.originalPath, f.storage FROM item parent JOIN item f
             ON (parent.isStack AND f.parentRowID=parent.rowID) OR (NOT parent.isStack AND f.rowID=parent.rowID)
             WHERE parent.id=? AND parent.parentRowID IS NULL AND parent.storage='moved'
             AND parent.deletedAt IS NULL ORDER BY f.rowID")?
            .query_map([id.as_bytes()], |row| Ok((row.get::<_, String>(0)?, PathBuf::from(row.get::<_, String>(1)?), row.get::<_, String>(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        if files.is_empty() || files.iter().any(|(_, _, storage)| storage != "moved") {
            return Err(PersistenceError::ItemUnavailable);
        }
        let mut paths = Vec::with_capacity(files.len());
        let result = (|| -> Result<(), PersistenceError> {
            for (index, (hash, original, _)) in files.iter().enumerate() {
                self.check(FileProgress::Preparing {
                    index,
                    total: files.len(),
                })?;
                let blob = content::blob_path(&self.writer.root, hash)?;
                restore_parent(&self.writer.root, original)?;
                let directory = tempfile::Builder::new()
                    .prefix(".wdrop-restore-")
                    .tempdir_in(original.parent().unwrap())?;
                let staged = directory.path().join("content");
                content::copy(&blob, &staged)?;
                if content::hash_with_progress(&staged, self.progress)?.0 != *hash {
                    return Err(PersistenceError::ItemUnavailable);
                }
                paths.push(publish(&self.writer.root, &staged, original, id)?);
                self.check(FileProgress::Restored {
                    completed: index + 1,
                    total: files.len(),
                })?;
            }
            self.check(FileProgress::Committing)?;
            if db.execute(
                "DELETE FROM item WHERE id=? AND storage='moved'",
                [id.as_bytes()],
            )? != 1
            {
                return Err(PersistenceError::ItemUnavailable);
            }
            db.commit()?;
            Ok(())
        })();
        if let Err(error) = result {
            self.writer.recover_locked()?;
            return Err(error);
        }
        (self.progress)(FileProgress::Committed);
        if self.writer.recover_locked().is_ok() {
            let _ = self.writer.reclaim_unused_content();
        }
        Ok(paths)
    }
}

fn publish(
    root: &Path,
    staged: &Path,
    original: &Path,
    item: Uuid,
) -> Result<PathBuf, PersistenceError> {
    let pending = root.join("blobs/.pending-moves");
    ensure_directory(&pending)?;
    let marker = pending.join(format!("{}.restore", Uuid::new_v4()));
    let inode = inode(staged)?;
    for candidate in super::candidates(original)? {
        let mut temporary = tempfile::Builder::new()
            .prefix(".writing-")
            .tempfile_in(&pending)?;
        let output = Output {
            item,
            path: candidate,
            inode,
        };
        serde_json::to_writer(&mut temporary, &output)?;
        temporary.as_file().sync_all()?;
        temporary.persist(&marker).map_err(|error| error.error)?;
        match rename_exclusive(staged, &output.path) {
            Ok(()) => return Ok(output.path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }
    unreachable!()
}
