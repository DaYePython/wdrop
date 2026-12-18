use crate::PersistenceError;
#[cfg(unix)]
use std::os::unix::ffi::{OsStrExt, OsStringExt};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
#[cfg(windows)]
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

const UNIX_PATH_ENCODING: &str = "unix-bytes";
const WINDOWS_PATH_ENCODING: &str = "windows-utf16le";
const UTF8_PATH_ENCODING: &str = "utf8";

pub(crate) fn valid_file_paths(paths: &[Vec<u8>], encoding: Option<&str>) -> bool {
    match encoding {
        Some(WINDOWS_PATH_ENCODING) => paths.iter().all(|path| path.len().is_multiple_of(2)),
        None | Some(UNIX_PATH_ENCODING | UTF8_PATH_ENCODING) => true,
        Some(_) => false,
    }
}

pub(crate) fn file_path_encoding() -> &'static str {
    #[cfg(unix)]
    {
        UNIX_PATH_ENCODING
    }
    #[cfg(windows)]
    {
        WINDOWS_PATH_ENCODING
    }
    #[cfg(not(any(unix, windows)))]
    {
        UTF8_PATH_ENCODING
    }
}

pub(crate) fn encode_file_path(path: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        path.as_os_str().as_bytes().to_vec()
    }
    #[cfg(windows)]
    {
        path.as_os_str()
            .encode_wide()
            .flat_map(u16::to_le_bytes)
            .collect()
    }
    #[cfg(not(any(unix, windows)))]
    {
        path.to_string_lossy().into_owned().into_bytes()
    }
}

pub(crate) fn decode_file_path(bytes: &[u8], encoding: Option<&str>) -> PathBuf {
    if encoding == Some(WINDOWS_PATH_ENCODING) {
        let wide = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect::<Vec<_>>();
        #[cfg(windows)]
        {
            return PathBuf::from(OsString::from_wide(&wide));
        }
        #[cfg(not(windows))]
        {
            return PathBuf::from(String::from_utf16_lossy(&wide));
        }
    }
    if encoding == Some(UTF8_PATH_ENCODING)
        || (cfg!(windows) && encoding != Some(UNIX_PATH_ENCODING))
        || (!cfg!(unix) && !cfg!(windows))
    {
        return PathBuf::from(String::from_utf8_lossy(bytes).into_owned());
    }
    #[cfg(unix)]
    {
        PathBuf::from(OsString::from_vec(bytes.to_vec()))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
    }
}

pub(crate) fn write_file(path: &Path, data: &[u8]) -> Result<(), PersistenceError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(path)?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}

pub(crate) fn create_private_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(path)
}

pub(crate) fn open_private_file(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    options.mode(0o600);
    let file = options.open(path)?;
    #[cfg(unix)]
    if file.metadata()?.permissions().mode() & 0o777 != 0o600 {
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

pub(crate) fn temporary_directory(directory: &Path) -> Result<tempfile::TempDir, PersistenceError> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(".").suffix(".writing");
    #[cfg(unix)]
    builder.permissions(fs::Permissions::from_mode(0o700));
    Ok(builder.tempdir_in(directory)?)
}
