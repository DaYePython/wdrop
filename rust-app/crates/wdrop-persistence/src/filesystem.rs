mod atomic;
mod metadata;
pub(crate) mod pending;
mod references;

pub(crate) use atomic::{inode, open_lock, rename_exclusive, sync_directory};
pub(crate) use metadata::{
    allocated_bytes, allocated_size, require_volume, same_storage_volume, same_volume,
};
pub(crate) use references::{bookmark, copy, kind, resolve_alias, resolve_bookmark, trash};
use std::path::PathBuf;

/// Clipboard URLs may also denote directories, links, pipes or devices.
pub(crate) fn read_regular_file(path: &std::path::Path, limit: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    if !path.is_absolute() || !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut options = std::fs::File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
    }
    let file = options.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(limit as u64 + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 == meta.len()).then_some(bytes)
}

pub(crate) fn data_directory() -> Result<PathBuf, std::env::VarError> {
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join("Library").join("Application Support"));
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .map(|home| home.join("AppData").join("Local"))
        });
    #[cfg(all(unix, not(target_os = "macos")))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .map(|home| home.join(".local").join("share"))
        });
    #[cfg(not(any(unix, windows)))]
    let base = std::env::var_os("HOME").map(PathBuf::from);
    base.ok_or(std::env::VarError::NotPresent)
}

#[cfg(target_os = "macos")]
pub(crate) fn image_extension(kind: &str) -> String {
    objc2_uniform_type_identifiers::UTType::typeWithIdentifier(
        &objc2_foundation::NSString::from_str(kind),
    )
    .and_then(|ty| ty.preferredFilenameExtension())
    .map(|ext| ext.to_string())
    .unwrap_or_else(|| "png".into())
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn image_extension(kind: &str) -> String {
    kind.rsplit('.').next().unwrap_or("png").to_owned()
}

pub(crate) fn is_image(type_id: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::NSString;
        use objc2_uniform_type_identifiers::{UTType, UTTypeImage};
        // SAFETY: UTTypeImage is available on all supported macOS versions.
        UTType::typeWithIdentifier(&NSString::from_str(type_id))
            .is_some_and(|ty| ty.conformsToType(unsafe { UTTypeImage }))
    }
    #[cfg(not(target_os = "macos"))]
    {
        matches!(
            type_id,
            "public.png"
                | "public.tiff"
                | "public.jpeg"
                | "public.heic"
                | "com.compuserve.gif"
                | "org.webmproject.webp"
                | "public.svg-image"
                | "com.microsoft.bmp"
        )
    }
}
