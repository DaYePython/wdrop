use crate::PersistenceError;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};
use tempfile::TempDir;
use wdrop_domain::StorageMode;

pub(crate) struct PreparedFile {
    pub path: String,
    pub name: String,
    pub kind: &'static str,
    pub size: i64,
    pub hash: Option<String>,
    pub bookmark: Option<Vec<u8>>,
    staging: Option<TempDir>,
}

/// Swift fingerprints the file URL as copied. Resolving symlinks here changes
/// the deduplication key, even for the common /tmp -> /private/tmp alias.
pub(crate) fn clipboard_reference(
    path: &Path,
    saved_bookmark: Option<Vec<u8>>,
) -> Result<PreparedFile, PersistenceError> {
    if !path.is_absolute() {
        return Err(PersistenceError::ItemUnavailable);
    }
    Ok(PreparedFile {
        path: path
            .to_str()
            .ok_or(PersistenceError::ItemUnavailable)?
            .to_owned(),
        name: path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(PersistenceError::ItemUnavailable)?
            .to_owned(),
        kind: kind(path),
        size: 0,
        hash: None,
        bookmark: saved_bookmark.or_else(|| bookmark(path).ok().flatten()),
        staging: None,
    })
}

pub(crate) fn prepare(
    path: &Path,
    root: &Path,
    storage: StorageMode,
) -> Result<PreparedFile, PersistenceError> {
    let source = path.canonicalize()?;
    if source.starts_with(root) || root.starts_with(&source) {
        return Err(PersistenceError::ItemUnavailable);
    }
    if storage == StorageMode::Moved
        && ["/System", "/Library", "/usr", "/bin", "/sbin", "/cores"]
            .iter()
            .any(|prefix| source.starts_with(prefix))
    {
        return Err(PersistenceError::ItemUnavailable);
    }
    let name = source
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(PersistenceError::ItemUnavailable)?
        .to_owned();
    let kind = kind(&source);
    let path = source
        .to_str()
        .ok_or(PersistenceError::ItemUnavailable)?
        .to_owned();
    let meta = source.metadata()?;
    if !meta.is_file() && !meta.is_dir() {
        return Err(PersistenceError::ItemUnavailable);
    }
    if storage == StorageMode::Reference {
        let bookmark = bookmark(&source)?;
        #[cfg(unix)]
        let size = std::os::unix::fs::MetadataExt::blocks(&meta) as i64 * 512;
        #[cfg(not(unix))]
        let size = meta.len() as i64;
        return Ok(PreparedFile {
            path,
            name,
            kind,
            size,
            hash: None,
            bookmark,
            staging: None,
        });
    }
    let staging = root.join("blobs/.staging");
    fs::create_dir_all(&staging)?;
    let stage = TempDir::new_in(staging)?;
    let temporary = stage.path().join("content");
    copy(&source, &temporary)?;
    let (hash, size) = hash_file(&temporary)?;
    Ok(PreparedFile {
        path,
        name,
        kind,
        size,
        hash: Some(hash),
        bookmark: None,
        staging: Some(stage),
    })
}

pub(crate) fn blob_path(root: &Path, hash: &str) -> Result<PathBuf, PersistenceError> {
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(PersistenceError::ItemUnavailable);
    }
    Ok(root.join("blobs").join(&hash[..2]).join(hash))
}

/// The caller holds the database writer transaction from installation to commit.
/// Drop only removes files created by this batch and restores originals on failure.
pub(crate) struct Batch<'a> {
    root: &'a Path,
    installed: Vec<PathBuf>,
    moved: Vec<(PathBuf, PathBuf)>,
}
impl<'a> Batch<'a> {
    pub fn new(root: &'a Path) -> Self {
        Self {
            root,
            installed: Vec::new(),
            moved: Vec::new(),
        }
    }
    pub fn install(&mut self, file: &PreparedFile) -> Result<(), PersistenceError> {
        let (Some(hash), Some(stage)) = (&file.hash, &file.staging) else {
            return Ok(());
        };
        let blob = blob_path(self.root, hash)?;
        if blob.try_exists()? {
            return Ok(());
        }
        fs::create_dir_all(blob.parent().unwrap())?;
        fs::rename(stage.path().join("content"), &blob)?;
        self.installed.push(blob);
        Ok(())
    }
    pub fn take_originals(&mut self, files: &[PreparedFile]) -> Result<(), PersistenceError> {
        for file in files {
            let original = Path::new(&file.path);
            let (hash, _) = hash_file(original)?;
            if file.hash.as_ref() != Some(&hash)
                || hash_file(&blob_path(self.root, &hash)?)?.0 != hash
            {
                return Err(PersistenceError::ItemUnavailable);
            }
            let recovery = trash(original)?;
            self.moved.push((original.to_path_buf(), recovery));
        }
        Ok(())
    }
    pub fn finish(mut self) {
        self.installed.clear();
        self.moved.clear();
    }
}
impl Drop for Batch<'_> {
    fn drop(&mut self) {
        for (original, recovery) in self.moved.drain(..).rev() {
            if original.try_exists().unwrap_or(true) || fs::rename(recovery, original).is_err() {
                return;
            }
        }
        for path in self.installed.drain(..) {
            if path.is_dir() {
                let _ = fs::remove_dir_all(path);
            } else {
                let _ = fs::remove_file(path);
            }
        }
    }
}

fn field(hasher: &mut Sha256, text: &str) {
    hasher.update(text.len().to_string());
    hasher.update(b":");
    hasher.update(text.as_bytes());
}

fn hash_file(path: &Path) -> io::Result<(String, i64)> {
    let mut hasher = Sha256::new();
    field(&mut hasher, "wdrop content v2");
    let mut size = 0;
    if path.is_dir() {
        field(&mut hasher, "directory");
        let mut entries = Vec::new();
        collect(path, &mut entries)?;
        entries.sort_unstable_by(|a, b| a.as_os_str().cmp(b.as_os_str()));
        for entry in entries {
            let relative = entry.strip_prefix(path).expect("subdirectory");
            field(
                &mut hasher,
                relative.to_str().ok_or(io::ErrorKind::InvalidData)?,
            );
            let meta = entry.symlink_metadata()?;
            if meta.is_symlink() {
                field(&mut hasher, "l");
                field(
                    &mut hasher,
                    fs::read_link(entry)?
                        .to_str()
                        .ok_or(io::ErrorKind::InvalidData)?,
                );
            } else if meta.is_dir() {
                field(&mut hasher, "d");
            } else {
                field(&mut hasher, "f");
                let (hash, bytes) = hash_file(&entry)?;
                field(&mut hasher, &hash);
                size += bytes;
            }
        }
    } else {
        field(&mut hasher, "file");
        if !path.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut source = fs::File::open(path)?;
        let mut chunk = vec![0u8; 1024 * 1024];
        loop {
            let count = source.read(&mut chunk)?;
            if count == 0 {
                break;
            }
            hasher.update(&chunk[..count]);
            size += count as i64;
        }
    }
    let hash = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok((hash, size))
}
fn collect(path: &Path, entries: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            collect(&entry.path(), entries)?;
        }
        entries.push(entry.path());
    }
    Ok(())
}

pub(crate) fn resolve_reference(
    bookmark: Option<&[u8]>,
    path: Option<&str>,
) -> Result<PathBuf, PersistenceError> {
    if let Some(file) = bookmark
        .and_then(resolve_bookmark)
        .filter(|path| path.exists())
    {
        return Ok(file);
    }
    path.map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.exists())
        .ok_or(PersistenceError::ItemUnavailable)
}

#[cfg(target_os = "macos")]
use objc2_foundation::{
    NSData, NSFileManager, NSString, NSURL, NSURLBookmarkCreationOptions,
    NSURLBookmarkResolutionOptions,
};

#[cfg(target_os = "macos")]
pub(crate) fn bookmark(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let url = NSURL::from_file_path(path).ok_or(io::ErrorKind::InvalidInput)?;
    let data = url
        .bookmarkDataWithOptions_includingResourceValuesForKeys_relativeToURL_error(
            NSURLBookmarkCreationOptions::empty(),
            None,
            None,
        )
        .map_err(|e| io::Error::other(e.to_string()))?;
    Ok(Some(data.to_vec()))
}
#[cfg(target_os = "macos")]
fn resolve_bookmark(data: &[u8]) -> Option<PathBuf> {
    let options =
        NSURLBookmarkResolutionOptions::WithoutUI | NSURLBookmarkResolutionOptions::WithoutMounting;
    // SAFETY: The nullable stale flag is not needed for read-only resolution.
    let url = unsafe {
        NSURL::URLByResolvingBookmarkData_options_relativeToURL_bookmarkDataIsStale_error(
            &NSData::with_bytes(data),
            options,
            None,
            std::ptr::null_mut(),
        )
    }
    .ok()?;
    url.to_file_path()
}
#[cfg(target_os = "macos")]
pub(crate) fn copy(source: &Path, destination: &Path) -> io::Result<()> {
    let src = NSURL::from_file_path(source).ok_or(io::ErrorKind::InvalidInput)?;
    let dst = NSURL::from_file_path(destination).ok_or(io::ErrorKind::InvalidInput)?;
    NSFileManager::defaultManager()
        .copyItemAtURL_toURL_error(&src, &dst)
        .map_err(|e| io::Error::other(e.to_string()))
}
#[cfg(target_os = "macos")]
fn trash(path: &Path) -> io::Result<PathBuf> {
    let url = NSURL::from_file_path(path).ok_or(io::ErrorKind::InvalidInput)?;
    let mut result = None;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, Some(&mut result))
        .map_err(|e| io::Error::other(e.to_string()))?;
    result
        .and_then(|url| url.to_file_path())
        .ok_or_else(|| io::Error::other("Missing trash recovery path"))
}
#[cfg(target_os = "macos")]
fn kind(path: &Path) -> &'static str {
    use objc2_uniform_type_identifiers::*;
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if path.is_dir() {
        return if ext.eq_ignore_ascii_case("app") {
            "app"
        } else {
            "folder"
        };
    }
    let Some(content_type) = UTType::typeWithFilenameExtension(&NSString::from_str(ext)) else {
        return "file";
    };
    if ext.eq_ignore_ascii_case("pkg") {
        return "installer";
    }
    // SAFETY: Each UTType constant is exported by UniformTypeIdentifiers on macOS 14+.
    let rules = unsafe {
        [
            (UTTypePDF, "pdf"),
            (UTTypeImage, "image"),
            (UTTypeMovie, "video"),
            (UTTypeAudio, "audio"),
            (UTTypeSpreadsheet, "spreadsheet"),
            (UTTypeCommaSeparatedText, "spreadsheet"),
            (UTTypePresentation, "presentation"),
            (UTTypeSourceCode, "code"),
            (UTTypeScript, "code"),
            (UTTypeJSON, "code"),
            (UTTypeXML, "code"),
            (UTTypeYAML, "code"),
            (UTTypeDiskImage, "installer"),
            (UTTypeArchive, "archive"),
            (UTTypeRTF, "document"),
            (UTTypeRTFD, "document"),
            (UTTypeFlatRTFD, "document"),
            (UTTypeHTML, "document"),
            (UTTypeText, "document"),
            (UTTypeContent, "document"),
        ]
    };
    rules
        .into_iter()
        .find(|(ty, _)| content_type.conformsToType(ty))
        .map_or("file", |(_, kind)| kind)
}
#[cfg(not(target_os = "macos"))]
fn kind(path: &Path) -> &'static str {
    if path.is_dir() { "folder" } else { "file" }
}
#[cfg(not(target_os = "macos"))]
pub(crate) fn bookmark(_path: &Path) -> io::Result<Option<Vec<u8>>> {
    Ok(None)
}
#[cfg(not(target_os = "macos"))]
fn resolve_bookmark(_data: &[u8]) -> Option<PathBuf> {
    None
}
#[cfg(not(target_os = "macos"))]
pub(crate) fn copy(source: &Path, destination: &Path) -> io::Result<()> {
    fs::copy(source, destination).map(|_| ())
}
#[cfg(not(target_os = "macos"))]
fn trash(_path: &Path) -> io::Result<PathBuf> {
    Err(io::ErrorKind::Unsupported.into())
}
