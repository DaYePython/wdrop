mod archive;
pub(crate) mod database;

use crate::{AppPaths, PersistenceError, filesystem, migrations};
use age::secrecy::ExposeSecret;
pub use age::secrecy::SecretString;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tempfile::{NamedTempFile, TempDir};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum TransferError {
    #[error("Invalid or incompatible data folder")]
    InvalidStore,
    #[error("Invalid or incomplete wdrop backup")]
    InvalidArchive,
    #[error("Passphrase required")]
    Locked,
    #[error("Incorrect passphrase or damaged backup")]
    Decryption,
    #[error("Operation cancelled")]
    Cancelled,
    #[error("The destination overlaps the data folder")]
    Overlap,
    #[error("Another operation is using the data folder")]
    Busy,
    #[error(transparent)]
    Storage(#[from] PersistenceError),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Zip(#[from] zip::result::ZipError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, TransferError>;

pub(crate) fn lock(path: &Path) -> Result<File> {
    let file = filesystem::open_lock(path)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(TransferError::Busy),
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);

impl Cancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn check(&self) -> Result<()> {
        if self.0.load(Ordering::Relaxed) {
            return Err(TransferError::Cancelled);
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Summary {
    pub created: DateTime<Utc>,
    pub items: u64,
    pub bytes: u64,
}

#[derive(Debug)]
pub struct PreparedRestore {
    pub summary: Summary,
    pub(crate) stage: TempDir,
}

pub fn export(
    paths: &AppPaths,
    writable: bool,
    destination: &Path,
    password: Option<SecretString>,
    cancel: &Cancellation,
) -> Result<()> {
    cancel.check()?;
    let parent = destination
        .parent()
        .ok_or(TransferError::Overlap)?
        .canonicalize()?;
    if parent.starts_with(paths.root.canonicalize()?) || destination.is_symlink() {
        return Err(TransferError::Overlap);
    }
    if password
        .as_ref()
        .is_some_and(|secret| secret.expose_secret().is_empty())
    {
        return Err(TransferError::Locked);
    }
    let mut output = NamedTempFile::new_in(&parent)?;
    let scratch = filesystem::pending::temporary_directory(&std::env::temp_dir())?;
    let _guard = writable
        .then(|| lock(&paths.root.join(".file-operations.lock")))
        .transpose()?;
    let (items, hashes) = database::export_snapshot(paths, scratch.path())?;
    cancel.check()?;
    let source = archive::Source {
        paths,
        items,
        hashes,
        database: scratch.path().join("wdrop.sqlite"),
        cancel,
    };
    if let Some(secret) = password {
        let encryptor = age::Encryptor::with_user_passphrase(secret);
        let mut stream = encryptor.wrap_output(output.as_file_mut())?;
        source.write(&mut stream)?;
        stream.finish()?;
    } else {
        source.write(output.as_file_mut())?;
    }
    cancel.check()?;
    output.as_file().sync_all()?;
    output.persist(destination).map_err(|error| error.error)?;
    filesystem::sync_directory(&parent)?;
    Ok(())
}

pub fn prepare_restore(
    paths: &AppPaths,
    backup: &Path,
    password: Option<SecretString>,
    cancel: &Cancellation,
) -> Result<PreparedRestore> {
    cancel.check()?;
    if !backup.symlink_metadata()?.is_file() {
        return Err(TransferError::InvalidArchive);
    }
    let mut input = BufReader::new(File::open(backup)?);
    let encrypted = input.fill_buf()?.starts_with(b"age-encryption.org/v1");
    let source = if encrypted {
        let secret = password.ok_or(TransferError::Locked)?;
        let decryptor =
            age::Decryptor::new_buffered(input).map_err(|_| TransferError::Decryption)?;
        let identity = age::scrypt::Identity::new(secret);
        let mut stream = decryptor
            .decrypt(std::iter::once(&identity as &dyn age::Identity))
            .map_err(|_| TransferError::Decryption)?;
        let mut decrypted = tempfile::tempfile_in(&paths.root)?;
        let mut buffer = vec![0; 128 * 1024];
        loop {
            cancel.check()?;
            let count = stream
                .read(&mut buffer)
                .map_err(|_| TransferError::Decryption)?;
            if count == 0 {
                break;
            }
            decrypted.write_all(&buffer[..count])?;
        }
        decrypted.rewind()?;
        decrypted
    } else {
        if password.is_some() {
            return Err(TransferError::InvalidArchive);
        }
        input.rewind()?;
        input.into_inner()
    };
    let stage = filesystem::pending::temporary_directory(&paths.root)?;
    let summary = archive::extract(source, stage.path(), cancel)?;
    cancel.check()?;
    Ok(PreparedRestore { stage, summary })
}

#[cfg(test)]
pub(crate) mod tests;
