use crate::PersistenceError;
#[cfg(any(target_os = "macos", windows))]
use std::path::Component;
use std::{fs, path::Path};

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
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = path;
    Ok(())
}

pub(crate) fn same_volume(first: &Path, second: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        matches!(
            (fs::metadata(first), fs::metadata(second)),
            (Ok(first), Ok(second)) if first.dev() == second.dev()
        )
    }
    #[cfg(windows)]
    {
        volume_root(first) == volume_root(second)
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

#[cfg(windows)]
fn volume_root(path: &Path) -> Option<String> {
    let canonical = fs::canonicalize(path).ok()?;
    Some(
        canonical
            .components()
            .next()?
            .as_os_str()
            .to_string_lossy()
            .to_uppercase(),
    )
}

#[cfg(target_os = "macos")]
pub(crate) fn same_storage_volume(source: &Path, library: &Path) -> bool {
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
pub(crate) fn allocated_bytes(path: &Path) -> i64 {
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

#[cfg(not(target_os = "macos"))]
pub(crate) use same_volume as same_storage_volume;

#[cfg(not(target_os = "macos"))]
pub(crate) fn allocated_bytes(path: &Path) -> i64 {
    path.symlink_metadata()
        .map_or(0, |metadata| allocated_size(&metadata))
}

pub(crate) fn allocated_size(metadata: &fs::Metadata) -> i64 {
    #[cfg(unix)]
    let bytes = std::os::unix::fs::MetadataExt::blocks(metadata).saturating_mul(512);
    #[cfg(not(unix))]
    let bytes = metadata.len();
    i64::try_from(bytes).unwrap_or(i64::MAX)
}
