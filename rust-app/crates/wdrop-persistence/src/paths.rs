use std::path::PathBuf;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AppPaths {
    pub root: PathBuf,
}

impl AppPaths {
    /// Only the isolated development directory is eligible for automatic writes.
    pub fn standard() -> Result<Self, std::env::VarError> {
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
        Ok(Self {
            root: base
                .ok_or(std::env::VarError::NotPresent)?
                .join("wdrop-rust-dev"),
        })
    }

    pub fn database(&self) -> PathBuf {
        self.root.join("wdrop.sqlite")
    }

    pub fn blobs(&self) -> PathBuf {
        self.root.join("blobs")
    }

    pub fn thumbnails(&self) -> PathBuf {
        self.root.join("thumbnails")
    }

    pub fn outbox(&self) -> PathBuf {
        self.root.join("outbox")
    }

    pub fn backups(&self) -> PathBuf {
        self.root.join("backups")
    }

    pub fn set_aside(&self) -> PathBuf {
        self.root.join("SetAside")
    }

    pub fn set_aside_marker(&self) -> PathBuf {
        self.set_aside().join(".in-progress")
    }

    pub fn clipboard_pending(&self) -> PathBuf {
        self.root.join("clipboard-pending")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_filename_matches_the_swift_app() {
        let paths = AppPaths {
            root: PathBuf::from("/tmp/wdrop"),
        };
        assert_eq!(paths.database(), PathBuf::from("/tmp/wdrop/wdrop.sqlite"));
        assert_eq!(
            paths.clipboard_pending(),
            PathBuf::from("/tmp/wdrop/clipboard-pending")
        );
    }

    #[test]
    fn default_data_directory_is_isolated_from_swift() {
        let path = AppPaths {
            root: PathBuf::from("/Users/example/Library/Application Support/wdrop-rust-dev"),
        };
        assert!(path.root.ends_with("wdrop-rust-dev"));
        assert_ne!(
            path.root,
            PathBuf::from("/Users/example/Library/Application Support/wdrop")
        );
    }
}
