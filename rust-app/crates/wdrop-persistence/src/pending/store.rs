use super::swift::SwiftContent;
use super::{
    AppPaths, ClipboardCutoffs, DateTime, Entry, PathBuf, PendingClipboardCapture,
    PersistenceError, Representation, Utc, Uuid,
};
use crate::{content, files::CapturedFile};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    },
    path::Path,
};

/// The open directory descriptor owns the lock. All mutations and scans use this guard.
pub(super) struct PendingClipboardStore {
    directory: PathBuf,
    lock: File,
}

pub(super) struct Record {
    pub id: Uuid,
    pub order: u64,
    pub at: DateTime<Utc>,
    sensitive: bool,
    path: PathBuf,
}

pub(super) struct Snapshot {
    pub capture: PendingClipboardCapture,
    pub files: Vec<CapturedFile>,
    pub swift_content: Option<SwiftContent>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Manifest {
    pub(super) version: u16,
    pub(super) capture_id: Uuid,
    pub(super) order: u64,
    pub(super) captured_at: DateTime<Utc>,
    #[serde(default)]
    pub(super) sensitive: Option<bool>,
    pub(super) formats: Vec<Format>,
    pub(super) file_paths: Vec<Vec<u8>>,
    #[serde(default)]
    pub(super) files: Vec<CapturedFile>,
    #[serde(skip)]
    pub(super) swift_content: Option<SwiftContent>,
    pub(super) source_app: Option<String>,
    pub(super) source_app_name: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Format {
    pub(super) item_index: usize,
    pub(super) type_id: String,
    pub(super) byte_length: Option<u64>,
}

pub(super) fn invalid(reason: &str) -> PersistenceError {
    PersistenceError::InvalidPendingCapture(reason.to_owned())
}

impl PendingClipboardStore {
    pub fn lock(root: &Path) -> Result<Self, PersistenceError> {
        let directory = AppPaths {
            root: root.to_owned(),
        }
        .clipboard_pending();
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)?;
        let lock = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
            .open(&directory)?;
        lock.lock()?;
        if lock.metadata()?.permissions().mode() & 0o777 != 0o700 {
            lock.set_permissions(fs::Permissions::from_mode(0o700))?;
        }
        Ok(Self { directory, lock })
    }

    pub(super) fn pending_path(&self, id: Uuid) -> PathBuf {
        self.directory.join(format!("{id}.pending"))
    }

    /// Commit only after every representation and the manifest are durable.
    pub fn persist(
        &self,
        capture: &PendingClipboardCapture,
        order: u64,
    ) -> Result<Option<Record>, PersistenceError> {
        capture.validate()?;
        let sensitive = if capture.file_paths.is_empty() {
            let Some(entry) = Entry::new(&capture.formats) else {
                return Ok(None);
            };
            entry.sensitive
        } else {
            false
        };
        let path = self.pending_path(capture.capture_id);
        if path.try_exists()? {
            let record = Record::open(path)?;
            if self.read(&record)?.capture != *capture {
                return Err(invalid("conflicting data for the same capture ID"));
            }
            return Ok(Some(record));
        }
        let temp = tempfile::Builder::new()
            .prefix(".")
            .suffix(".writing")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(&self.directory)?;
        let mut formats = Vec::with_capacity(capture.formats.len());
        for (index, format) in capture.formats.iter().enumerate() {
            write_file(&temp.path().join(format!("{index}.data")), &format.data)?;
            formats.push(Format {
                item_index: format.item_index,
                type_id: format.type_id.clone(),
                byte_length: Some(format.data.len() as u64),
            });
        }
        let manifest = Manifest {
            version: 1,
            capture_id: capture.capture_id,
            order,
            captured_at: capture.captured_at,
            sensitive: Some(sensitive),
            swift_content: None,
            files: capture
                .file_paths
                .iter()
                .map(|path| CapturedFile {
                    id: if capture.file_paths.len() == 1 {
                        capture.capture_id
                    } else {
                        Uuid::new_v4()
                    },
                    bookmark: content::bookmark(path).ok().flatten(),
                })
                .collect(),
            formats,
            file_paths: capture
                .file_paths
                .iter()
                .map(|path| path.as_os_str().as_bytes().to_vec())
                .collect(),
            source_app: capture.source_app.clone(),
            source_app_name: capture.source_app_name.clone(),
        };
        write_file(
            &temp.path().join("manifest.json"),
            &serde_json::to_vec(&manifest)?,
        )?;
        File::open(temp.path())?.sync_all()?;
        fs::rename(temp.path(), &path)?;
        self.lock.sync_all()?;
        Ok(Some(Record {
            id: capture.capture_id,
            order,
            at: capture.captured_at,
            sensitive,
            path,
        }))
    }

    pub fn records(&self) -> Result<Vec<Record>, PersistenceError> {
        let mut records = Vec::new();
        for entry in fs::read_dir(&self.directory)? {
            let path = entry?.path();
            if is_partial(&path) {
                remove_path(&path)?;
            } else if path.extension().is_some_and(|ext| ext == "pending") {
                records.push(Record::open(path)?);
            }
        }
        records.sort_by_key(|record| (record.order, record.id));
        Ok(records)
    }

    pub fn read(&self, record: &Record) -> Result<Snapshot, PersistenceError> {
        let manifest = Manifest::open(&record.path)?;
        Ok(Snapshot {
            capture: manifest.read_capture(&record.path)?,
            files: manifest.files,
            swift_content: manifest.swift_content,
        })
    }

    pub fn prune(
        &self,
        records: &mut Vec<Record>,
        cutoffs: &ClipboardCutoffs,
    ) -> Result<(), PersistenceError> {
        for record in records.iter() {
            if cutoffs.expired(record.at, record.sensitive) {
                self.remove(record)?;
            }
        }
        records.retain(|record| !cutoffs.expired(record.at, record.sensitive));
        Ok(())
    }

    pub fn remove(&self, record: &Record) -> Result<(), PersistenceError> {
        // Atomically retire the record so a crash during recursive deletion cannot
        // leave a partially deleted .pending directory that blocks recovery.
        let retired = self.directory.join(format!(".{}.writing", Uuid::new_v4()));
        fs::rename(&record.path, &retired)?;
        self.lock.sync_all()?;
        fs::remove_dir_all(retired)?;
        Ok(())
    }

    pub fn remove_all(&self) -> Result<(), PersistenceError> {
        for entry in fs::read_dir(&self.directory)? {
            let path = entry?.path();
            if is_partial(&path) || path.extension().is_some_and(|ext| ext == "pending") {
                remove_path(&path)?;
            }
        }
        self.lock.sync_all()?;
        Ok(())
    }
}

impl Record {
    fn open(path: PathBuf) -> Result<Self, PersistenceError> {
        let manifest = Manifest::open(&path)?;
        let sensitive = match manifest.sensitive {
            Some(value) => value,
            // Early development builds omitted sensitivity from the manifest.
            None => manifest.read_capture(&path)?.sensitive(),
        };
        Ok(Self {
            id: manifest.capture_id,
            order: manifest.order,
            at: manifest.captured_at,
            sensitive,
            path,
        })
    }
}

impl Manifest {
    fn open(path: &Path) -> Result<Self, PersistenceError> {
        if !fs::symlink_metadata(path)?.is_dir() {
            return Err(invalid("expected a pending directory"));
        }
        let bytes = read_file(&path.join("manifest.json"))?;
        let manifest: Self = match serde_json::from_slice(&bytes) {
            Ok(manifest) => manifest,
            Err(_) => {
                return serde_json::from_slice::<super::swift::SwiftManifest>(&bytes)?
                    .into_manifest();
            }
        };
        if manifest.version != 1
            || (!manifest.files.is_empty() && manifest.files.len() != manifest.file_paths.len())
            || manifest
                .formats
                .iter()
                .any(|format| format.byte_length.is_none())
            || path.file_stem().and_then(|s| s.to_str()) != Some(&manifest.capture_id.to_string())
        {
            return Err(invalid(
                "manifest version or capture ID does not match the record",
            ));
        }
        Ok(manifest)
    }

    fn read_capture(&self, path: &Path) -> Result<PendingClipboardCapture, PersistenceError> {
        let mut formats = Vec::with_capacity(self.formats.len());
        for (index, format) in self.formats.iter().enumerate() {
            let data = read_file(&path.join(format!("{index}.data")))?;
            if format
                .byte_length
                .is_some_and(|size| data.len() as u64 != size)
            {
                return Err(invalid("format data length does not match the manifest"));
            }
            formats.push(Representation {
                item_index: format.item_index,
                type_id: format.type_id.clone(),
                data,
            });
        }
        let capture = PendingClipboardCapture {
            capture_id: self.capture_id,
            captured_at: self.captured_at,
            formats,
            file_paths: self
                .file_paths
                .iter()
                .map(|bytes| PathBuf::from(std::ffi::OsString::from_vec(bytes.clone())))
                .collect(),
            source_app: self.source_app.clone(),
            source_app_name: self.source_app_name.clone(),
        };
        capture.validate()?;
        Ok(capture)
    }
}

fn write_file(path: &Path, data: &[u8]) -> Result<(), PersistenceError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}

fn read_file(path: &Path) -> Result<Vec<u8>, PersistenceError> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(invalid("expected a regular pending file"));
    }
    Ok(fs::read(path)?)
}

fn is_partial(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        name.as_bytes().starts_with(b".") && name.as_bytes().ends_with(b".writing")
    })
}

fn remove_path(path: &Path) -> std::io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}
