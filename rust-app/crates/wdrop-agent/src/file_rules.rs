use std::{
    fs, io,
    path::{Path, PathBuf},
};
use wdrop_agent_protocol::{AgentToolError, CallToken};
use wdrop_persistence::AppPaths;

/// Enforces file import and export boundaries for local MCP agents (D-11, D-69):
/// - Rejects relative paths, NUL bytes, non-regular/non-directory nodes,
///   system-protected trees, and any wdrop private data directory.
/// - Rejects directory symlinks/junctions whose targets escape the directory root (`NeedsUser`).
pub struct AgentFileRules {
    private_roots: Vec<PathBuf>,
    protected_roots: Vec<PathBuf>,
}

impl AgentFileRules {
    pub fn new(current_root: &Path) -> Self {
        let mut private_roots = Vec::new();
        push_canonical_or_clean(&mut private_roots, current_root);

        if let Some(parent) = current_root.parent() {
            for sibling in ["wdrop", "wdrop-dev", "wdrop-beta", "wdrop-rust-dev"] {
                push_canonical_or_clean(&mut private_roots, &parent.join(sibling));
            }
        }
        if let Ok(standard) = AppPaths::standard() {
            let std_root = &standard.root;
            push_canonical_or_clean(&mut private_roots, std_root);
            if let Some(parent) = std_root.parent() {
                for sibling in ["wdrop", "wdrop-dev", "wdrop-beta", "wdrop-rust-dev"] {
                    push_canonical_or_clean(&mut private_roots, &parent.join(sibling));
                }
            }
        }

        let mut protected_roots = Vec::new();
        #[cfg(unix)]
        {
            for prefix in [
                "/System",
                "/Library",
                "/usr",
                "/bin",
                "/sbin",
                "/cores",
                "/dev",
                "/etc",
                "/private/etc",
                "/private/var/db",
                "/private/var/root",
            ] {
                push_canonical_or_clean(&mut protected_roots, Path::new(prefix));
            }
        }
        #[cfg(windows)]
        {
            if let Some(windir) = std::env::var_os("SystemRoot") {
                push_canonical_or_clean(&mut protected_roots, Path::new(&windir));
            } else {
                push_canonical_or_clean(&mut protected_roots, Path::new(r"C:\Windows"));
            }
        }

        Self {
            private_roots,
            protected_roots,
        }
    }

    pub fn validate_import_path(
        &self,
        raw: &str,
        token: &CallToken,
    ) -> Result<PathBuf, AgentToolError> {
        if raw.is_empty() || raw.as_bytes().contains(&0) || !is_explicit_absolute(raw) {
            return Err(AgentToolError::InvalidArgument);
        }
        if token.is_cancelled() {
            return Err(AgentToolError::Unavailable);
        }
        let resolved = fs::canonicalize(raw).map_err(|_| AgentToolError::FileUnavailable)?;
        self.validate_import(&resolved, token)?;
        Ok(resolved)
    }

    pub(crate) fn validate_import(
        &self,
        resolved: &Path,
        token: &CallToken,
    ) -> Result<(), AgentToolError> {
        self.validate_import_location(resolved)?;
        self.require_readable_regular_or_dir(resolved)?;
        self.validate_directory(resolved, true, token)
    }

    pub fn validate_export_reference(
        &self,
        path: &Path,
        token: &CallToken,
    ) -> Result<PathBuf, AgentToolError> {
        if token.is_cancelled() {
            return Err(AgentToolError::Unavailable);
        }
        let resolved = fs::canonicalize(path).map_err(|_| AgentToolError::FileUnavailable)?;
        if self.is_private(&resolved) {
            return Err(AgentToolError::FileUnavailable);
        }
        self.require_readable_regular_or_dir(&resolved)
            .map_err(|_| AgentToolError::FileUnavailable)?;
        self.validate_directory(&resolved, false, token)?;
        Ok(resolved)
    }

    pub fn validate_exported_directory(
        &self,
        path: &Path,
        token: &CallToken,
    ) -> Result<(), AgentToolError> {
        self.validate_directory(path, false, token)
    }

    pub fn is_private(&self, path: &Path) -> bool {
        let normalized = normalize_for_compare(path);
        self.private_roots.iter().any(|root| {
            let root_norm = normalize_for_compare(root);
            path_contains(&normalized, &root_norm) || path_contains(&root_norm, &normalized)
        })
    }

    fn validate_import_location(&self, resolved: &Path) -> Result<(), AgentToolError> {
        if self.is_private(resolved) {
            return Err(AgentToolError::InvalidArgument);
        }
        let normalized = normalize_for_compare(resolved);
        for root in &self.protected_roots {
            let root_norm = normalize_for_compare(root);
            if path_contains(&normalized, &root_norm) || path_contains(&root_norm, &normalized) {
                return Err(AgentToolError::InvalidArgument);
            }
        }
        Ok(())
    }

    fn require_readable_regular_or_dir(&self, path: &Path) -> Result<(), AgentToolError> {
        let meta = fs::metadata(path).map_err(|err| match err.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied => {
                AgentToolError::FileUnavailable
            }
            _ => AgentToolError::InvalidArgument,
        })?;
        if meta.is_file() {
            fs::File::open(path).map_err(|_| AgentToolError::FileUnavailable)?;
            Ok(())
        } else if meta.is_dir() {
            fs::read_dir(path).map_err(|_| AgentToolError::FileUnavailable)?;
            Ok(())
        } else {
            Err(AgentToolError::InvalidArgument)
        }
    }

    fn validate_directory(
        &self,
        url: &Path,
        for_import: bool,
        token: &CallToken,
    ) -> Result<(), AgentToolError> {
        let Ok(meta) = fs::symlink_metadata(url) else {
            return Err(AgentToolError::FileUnavailable);
        };
        if !meta.is_dir() {
            return Ok(());
        }
        let root = fs::canonicalize(url).map_err(|_| AgentToolError::FileUnavailable)?;
        let mut stack = vec![url.to_path_buf()];
        while let Some(dir) = stack.pop() {
            if token.is_cancelled() {
                return Err(AgentToolError::Unavailable);
            }
            let entries = fs::read_dir(&dir).map_err(|_| AgentToolError::FileUnavailable)?;
            for entry in entries {
                if token.is_cancelled() {
                    return Err(AgentToolError::Unavailable);
                }
                let entry = entry.map_err(|_| AgentToolError::FileUnavailable)?;
                let entry_path = entry.path();
                let entry_meta = fs::symlink_metadata(&entry_path)
                    .map_err(|_| AgentToolError::FileUnavailable)?;
                if entry_meta.file_type().is_symlink() {
                    let target =
                        fs::canonicalize(&entry_path).map_err(|_| AgentToolError::NeedsUser)?;
                    if !target.starts_with(&root) {
                        return Err(AgentToolError::NeedsUser);
                    }
                } else if entry_meta.is_dir() {
                    if for_import {
                        self.require_readable_regular_or_dir(&entry_path)?;
                    }
                    stack.push(entry_path);
                } else if for_import {
                    self.require_readable_regular_or_dir(&entry_path)?;
                }
            }
        }
        Ok(())
    }
}

fn is_explicit_absolute(raw: &str) -> bool {
    #[cfg(unix)]
    {
        raw.starts_with('/')
    }
    #[cfg(windows)]
    {
        Path::new(raw).is_absolute()
    }
}

fn push_canonical_or_clean(list: &mut Vec<PathBuf>, path: &Path) {
    let candidate = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !list.contains(&candidate) {
        list.push(candidate);
    }
}

fn normalize_for_compare(path: &Path) -> String {
    let raw = path.to_string_lossy();
    #[cfg(windows)]
    {
        let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
        stripped
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        let trimmed = raw.trim_end_matches('/');
        if trimmed.is_empty() {
            "/".to_owned()
        } else {
            trimmed.to_lowercase()
        }
    }
}

fn path_contains(path: &str, directory: &str) -> bool {
    if path == directory {
        return true;
    }
    #[cfg(windows)]
    let sep = '\\';
    #[cfg(not(windows))]
    let sep = '/';

    if directory.len() == 1 && directory.starts_with(sep) {
        return path.starts_with(sep);
    }
    path.strip_prefix(directory)
        .is_some_and(|rest| rest.starts_with(sep))
}
