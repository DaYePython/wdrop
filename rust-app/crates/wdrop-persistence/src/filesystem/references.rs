#[cfg(not(target_os = "macos"))]
use std::fs;
use std::{
    io,
    path::{Path, PathBuf},
};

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
pub(crate) fn resolve_alias(path: &Path) -> Option<PathBuf> {
    let url = NSURL::from_file_path(path)?;
    let options =
        NSURLBookmarkResolutionOptions::WithoutUI | NSURLBookmarkResolutionOptions::WithoutMounting;
    NSURL::URLByResolvingAliasFileAtURL_options_error(&url, options)
        .ok()?
        .to_file_path()
}
#[cfg(target_os = "macos")]
pub(crate) fn resolve_bookmark(data: &[u8]) -> Option<(PathBuf, bool)> {
    let options =
        NSURLBookmarkResolutionOptions::WithoutUI | NSURLBookmarkResolutionOptions::WithoutMounting;
    let mut stale = Default::default();
    // SAFETY: the local flag stays live until Foundation returns.
    let url = unsafe {
        NSURL::URLByResolvingBookmarkData_options_relativeToURL_bookmarkDataIsStale_error(
            &NSData::with_bytes(data),
            options,
            None,
            &mut stale,
        )
    }
    .ok()?;
    Some((url.to_file_path()?, stale.as_bool()))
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
pub(crate) fn trash(path: &Path) -> io::Result<()> {
    let url = NSURL::from_file_path(path).ok_or(io::ErrorKind::InvalidInput)?;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|e| io::Error::other(e.to_string()))
}
#[cfg(target_os = "macos")]
pub(crate) fn kind(path: &Path) -> &'static str {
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
pub(crate) fn kind(path: &Path) -> &'static str {
    if path.is_dir() { "folder" } else { "file" }
}
#[cfg(not(target_os = "macos"))]
pub(crate) fn bookmark(_path: &Path) -> io::Result<Option<Vec<u8>>> {
    Ok(None)
}
#[cfg(not(target_os = "macos"))]
pub(crate) fn resolve_bookmark(_data: &[u8]) -> Option<(PathBuf, bool)> {
    None
}
#[cfg(not(target_os = "macos"))]
pub(crate) fn copy(source: &Path, destination: &Path) -> io::Result<()> {
    fs::copy(source, destination).map(|_| ())
}
#[cfg(not(target_os = "macos"))]
pub(crate) fn trash(path: &Path) -> io::Result<()> {
    ::trash::delete(path).map_err(|error| io::Error::other(error.to_string()))
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn resolve_alias(_: &Path) -> Option<PathBuf> {
    None
}
