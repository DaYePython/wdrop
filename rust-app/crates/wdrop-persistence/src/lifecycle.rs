//! File operations that must survive a restart across the SQLite commit boundary.
mod moves;
mod references;
mod restore;
use crate::{AppPaths, DatabaseWriter, PersistenceError, content};
use rusqlite::Connection;
use std::{
    fs::{self, File},
    io,
    path::{Component, Path, PathBuf},
    sync::Arc,
};
use uuid::Uuid;
use wdrop_domain::{StorageMode, Zone};

/// Return false from the progress callback to cancel before commit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileProgress {
    Preparing { index: usize, total: usize },
    Reading { bytes: u64 },
    Moved { completed: usize, total: usize },
    Restored { completed: usize, total: usize },
    Committing,
    Committed,
}

pub struct FileLifecycle<'a> {
    pub(crate) writer: &'a DatabaseWriter,
    pub(crate) progress: &'a dyn Fn(FileProgress) -> bool,
}

impl<'a> FileLifecycle<'a> {
    pub fn with_progress(mut self, progress: &'a dyn Fn(FileProgress) -> bool) -> Self {
        self.progress = progress;
        self
    }

    pub(crate) fn check(&self, progress: FileProgress) -> Result<(), PersistenceError> {
        if !(self.progress)(progress) {
            return Err(PersistenceError::Cancelled);
        }
        Ok(())
    }

    pub fn import_files(
        &self,
        paths: &[PathBuf],
        zone: Zone,
        storage: StorageMode,
        collection: Option<Uuid>,
    ) -> Result<i64, PersistenceError> {
        self.store_files(
            paths,
            zone,
            storage,
            collection,
            crate::writer::Capture::new(None, None),
            &[],
        )?
        .ok_or(PersistenceError::ItemUnavailable)
    }
}

/// Shared flock for writable file work. The updater takes LOCK_EX on the same
/// file before relaunch. Acquire this *before* starting a database transaction.
#[derive(Clone)]
pub struct FileOperationGuard {
    _file: Arc<File>,
}

impl FileOperationGuard {
    pub fn acquire(root: &Path) -> io::Result<Self> {
        let file = open_lock(&root.join(".file-operations.lock"))?;
        file.lock_shared()?;
        Ok(Self {
            _file: Arc::new(file),
        })
    }
}

impl DatabaseWriter {
    pub fn file_lifecycle(&self) -> FileLifecycle<'_> {
        FileLifecycle {
            writer: self,
            progress: &|_| true,
        }
    }

    pub fn file_operation_guard(&self) -> Result<FileOperationGuard, PersistenceError> {
        require_volume(&self.root)?;
        Ok(FileOperationGuard::acquire(&self.root)?)
    }
}

pub(crate) fn require_volume(path: &Path) -> Result<(), PersistenceError> {
    #[cfg(target_os = "macos")]
    {
        if let Ok(relative) = path.strip_prefix("/Volumes")
            && let Some(Component::Normal(name)) = relative.components().next()
        {
            let volume = Path::new("/Volumes").join(name);
            if !volume.try_exists()? {
                return Err(PersistenceError::VolumeUnavailable(volume));
            }
        }
    }
    #[cfg(windows)]
    {
        use std::path::Prefix;
        if path.has_root()
            && let Some(Component::Prefix(prefix)) = path.components().next()
            && matches!(
                prefix.kind(),
                Prefix::Disk(_)
                    | Prefix::VerbatimDisk(_)
                    | Prefix::UNC(..)
                    | Prefix::VerbatimUNC(..)
                    | Prefix::Verbatim(_)
            )
        {
            let volume = path.ancestors().last().unwrap_or(path).to_path_buf();
            if !volume.try_exists()? {
                return Err(PersistenceError::VolumeUnavailable(volume));
            }
        }
    }
    Ok(())
}

/// Inspect the directory entry itself. A dangling symlink still occupies a name.
fn metadata(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match path.symlink_metadata() {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn directory(path: &Path) -> io::Result<bool> {
    match metadata(path)? {
        None => Ok(false),
        Some(meta) if meta.is_dir() => Ok(true),
        Some(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("expected directory at {}", path.display()),
        )),
    }
}

pub(crate) fn ensure_directory(path: &Path) -> io::Result<()> {
    match fs::create_dir(path) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && directory(path)? => Ok(()),
        result => result,
    }
}

pub(crate) fn open_lock(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

pub(crate) fn sync_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        File::open(path)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

pub(crate) fn directory_lock_path(directory: &Path) -> PathBuf {
    let name = directory
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("directory");
    directory.with_file_name(format!(".{name}.lock"))
}

pub(crate) fn prepare_store(
    root: &Path,
    database: &Path,
) -> Result<(File, FileOperationGuard), PersistenceError> {
    let root = if root.as_os_str().is_empty() {
        Path::new(".")
    } else {
        root
    };
    require_volume(root)?;
    fs::create_dir_all(root)?;
    let operation = FileOperationGuard::acquire(root)?;
    let lock = open_lock(&root.join(".store.lock"))?;
    lock.lock_shared()?;
    let paths = AppPaths {
        root: root.to_owned(),
    };
    if database.file_name() == paths.database().file_name()
        && directory(&paths.set_aside())?
        && metadata(&paths.set_aside_marker())?.is_some()
    {
        lock.unlock()?;
        lock.try_lock().map_err(io::Error::from)?;
        finish_set_aside(&paths)?;
        lock.lock_shared()?;
    }
    Ok((lock, operation))
}

fn finish_set_aside(paths: &AppPaths) -> Result<(), PersistenceError> {
    let marker = paths.set_aside_marker();
    let Some(meta) = metadata(&marker)? else {
        return Ok(());
    };
    if !meta.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid SetAside marker").into());
    }
    let name = fs::read_to_string(&marker)?;
    if name.is_empty() || name.contains('/') || matches!(name.as_str(), "." | ".." | ".in-progress")
    {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid SetAside name").into());
    }
    let destination = paths.set_aside().join(name);
    ensure_directory(&destination)?;
    for name in [
        "wdrop.sqlite",
        "wdrop.sqlite-wal",
        "wdrop.sqlite-shm",
        "wdrop.sqlite-journal",
        "blobs",
    ] {
        let source = paths.root.join(name);
        if metadata(&source)?.is_some() {
            move_available(&source, &destination.join(name))?;
        }
    }
    fs::remove_file(marker)?;
    Ok(())
}

fn candidates(path: &Path) -> io::Result<impl Iterator<Item = PathBuf> + '_> {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or(io::ErrorKind::InvalidInput)?;
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .map_or(String::new(), |ext| format!(".{ext}"));
    Ok(std::iter::once(path.to_path_buf()).chain(
        (2u64..).map(move |number| path.with_file_name(format!("{stem} {number}{extension}"))),
    ))
}

fn move_available(source: &Path, path: &Path) -> io::Result<PathBuf> {
    for candidate in candidates(path)? {
        match rename_exclusive(source, &candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    unreachable!()
}

/// Finder or another process can claim the name between an existence check and rename.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn rename_exclusive(source: &Path, destination: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(source.as_os_str().as_bytes())?;
    let to = CString::new(destination.as_os_str().as_bytes())?;
    // SAFETY: both C strings are NUL terminated and live throughout this call.
    let result = unsafe {
        #[cfg(target_os = "macos")]
        {
            libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL)
        }
        #[cfg(target_os = "linux")]
        {
            libc::renameat2(
                libc::AT_FDCWD,
                from.as_ptr(),
                libc::AT_FDCWD,
                to.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        }
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(windows)]
pub(crate) fn rename_exclusive(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{MOVE_FILE_FLAGS, MoveFileExW};
    use windows::core::PCWSTR;

    let from: Vec<u16> = source
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let to: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let result = unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            MOVE_FILE_FLAGS(0),
        )
    };
    if result.is_ok() {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if matches!(error.raw_os_error(), Some(80 | 183)) {
        Err(io::ErrorKind::AlreadyExists.into())
    } else {
        Err(error)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub(crate) fn rename_exclusive(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Summary of completed recovery work. Retrying an already recovered store returns zeroes.
#[derive(Default, Debug, Eq, PartialEq)]
pub struct FileMoveRecovery {
    pub restored: Vec<PathBuf>,
    pub committed: usize,
    pub trashed: usize,
}

impl DatabaseWriter {
    pub fn recover_file_moves(&self) -> Result<FileMoveRecovery, PersistenceError> {
        let _operation = self.file_operation_guard()?;
        self.recover_locked()
    }

    pub(crate) fn recover_locked(&self) -> Result<FileMoveRecovery, PersistenceError> {
        let blobs = self.root.join("blobs");
        let mut report = FileMoveRecovery::default();
        if !directory(&blobs)? {
            return Ok(report);
        }
        let pending = blobs.join(".pending-moves");
        if directory(&pending)? {
            let tx = self.transaction()?;
            for marker in fs::read_dir(&pending)? {
                let marker = marker?;
                let name = marker.file_name();
                let Some(hash) = name.to_str() else { continue };
                if !marker.file_type()?.is_file() {
                    continue;
                }
                if hash.starts_with(".writing-") {
                    fs::remove_file(marker.path())?;
                } else if hash.ends_with(".restore") {
                    restore::recover(self, &tx, &marker.path())?;
                } else if hash.ends_with(".json") {
                    moves::recover(self, &tx, &marker.path(), &mut report)?;
                } else if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                    recover_swift(self, &tx, hash, &marker.path(), &mut report)?;
                }
            }
            tx.commit()?;
        }
        self.recover_staging(&blobs.join(".staging"), &mut report)?;
        Ok(report)
    }

    fn recover_staging(
        &self,
        staging: &Path,
        report: &mut FileMoveRecovery,
    ) -> Result<(), PersistenceError> {
        if !directory(staging)? {
            return Ok(());
        }
        let lock = open_lock(&self.root.join(".staging.lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Ok(()),
            Err(fs::TryLockError::Error(error)) => return Err(error.into()),
        }
        for entry in fs::read_dir(staging)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if entry.file_type()?.is_symlink() {
                continue;
            }
            if name.starts_with(".wdrop-copy-") && entry.file_type()?.is_dir() {
                // Our temporary directories only ever contain disposable copies.
                fs::remove_dir_all(entry.path())?;
            } else if Uuid::try_parse(name).is_ok() {
                // A Swift staging entry may be the user's only original.
                (self.trash)(&entry.path())?;
                report.trashed += 1;
            }
        }
        Ok(())
    }
}

fn recover_swift(
    writer: &DatabaseWriter,
    db: &Connection,
    hash: &str,
    marker: &Path,
    report: &mut FileMoveRecovery,
) -> Result<(), PersistenceError> {
    let root = &writer.root;
    let blob = content::blob_path(root, hash)?;
    let in_use = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM item WHERE blobHash=?)",
        [hash],
        |row| row.get::<_, bool>(0),
    )?;
    if in_use {
        report.committed += 1;
    } else if metadata(&blob)?.is_some() {
        let original = fs::read_to_string(marker)?;
        if original.is_empty() {
            (writer.trash)(&blob)?;
            report.trashed += 1;
        } else {
            let original = Path::new(&original);
            restore_parent(root, original)?;
            let restored = match move_available(&blob, original) {
                Ok(path) => path,
                Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
                    let copy = tempfile::Builder::new()
                        .prefix(".wdrop-restore-")
                        .tempdir_in(original.parent().unwrap())?;
                    let staged = copy.path().join("content");
                    content::copy(&blob, &staged)?;
                    if content::hash_file(&staged)?.0 != hash {
                        return Err(PersistenceError::ItemUnavailable);
                    }
                    let restored = move_available(&staged, original)?;
                    // Leave the redundant blob for ordinary unreferenced content cleanup.
                    restored
                }
                Err(error) => return Err(error.into()),
            };
            report.restored.push(restored);
        }
    }
    fs::remove_file(marker)?;
    Ok(())
}

fn restore_parent(root: &Path, original: &Path) -> Result<(), PersistenceError> {
    if !original.is_absolute()
        || original.file_name().is_none()
        || original
            .components()
            .any(|part| part == Component::ParentDir)
    {
        return Err(PersistenceError::ItemUnavailable);
    }
    require_volume(original)?;
    let parent = original.parent().ok_or(PersistenceError::ItemUnavailable)?;
    let existing = parent
        .ancestors()
        .find(|p| p.exists())
        .ok_or(PersistenceError::ItemUnavailable)?;
    if existing.canonicalize()?.starts_with(root.canonicalize()?) {
        return Err(PersistenceError::ItemUnavailable);
    }
    fs::create_dir_all(parent)?;
    Ok(())
}
