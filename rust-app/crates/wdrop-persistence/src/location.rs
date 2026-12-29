use crate::{
    AppPaths, ClipboardQueue, DatabaseWriter,
    backup::{PreparedRestore, Result, TransferError, database, lock},
    filesystem::{self, pending::create_private_dir},
    lifecycle,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[cfg(test)]
mod tests;
mod transfer;

#[derive(Clone)]
pub struct Locations {
    pub legacy: PathBuf,
    pub installed: PathBuf,
    config: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct State {
    #[serde(rename = "dataDirectory")]
    active: PathBuf,
    previous: Option<PathBuf>,
    pending: Option<Pending>,
}

#[derive(Serialize, Deserialize, Clone)]
enum Pending {
    Move {
        destination: PathBuf,
        copy: bool,
    },
    Copying {
        destination: PathBuf,
        stage: String,
    },
    Publish {
        destination: PathBuf,
        stage: String,
    },
    Restore {
        stage: String,
        id: Uuid,
        phase: Phase,
    },
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
enum Phase {
    Prepare,
    Saving,
    Installing,
    Returning,
    Reverting,
}

pub struct OpenedStore {
    pub paths: AppPaths,
    pub fallback: bool,
    pub changed: bool,
    pub previous: Option<PathBuf>,
}

pub enum Change {
    Location { destination: PathBuf, copy: bool },
    Restore(PreparedRestore),
}

fn store(root: &Path) -> AppPaths {
    AppPaths {
        root: root.to_owned(),
    }
}

fn validate_directory(root: &Path) -> Result<()> {
    filesystem::require_volume(root)?;
    if !root.is_absolute() || !lifecycle::directory(root)? || root.join("wdrop.sqlite").is_symlink()
    {
        return Err(TransferError::InvalidStore);
    }
    Ok(())
}

fn writable(root: &Path) -> Result<()> {
    validate_directory(root)?;
    tempfile::NamedTempFile::new_in(root)?.close()?;
    Ok(())
}

fn available_directory(root: &Path) -> Result<()> {
    filesystem::require_volume(root)?;
    if !root.try_exists()? {
        create_private_dir(root)?;
    }
    writable(root)
}

fn contains_store(root: &Path) -> Result<bool> {
    let paths = store(root);
    Ok(paths.database().try_exists()? || paths.set_aside_marker().try_exists()?)
}

fn empty(root: &Path) -> Result<bool> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_type()?.is_file()
            || !matches!(
                entry.file_name().to_str(),
                Some(".DS_Store" | "desktop.ini")
            )
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn separate_destination(source: &Path, destination: &Path) -> Result<PathBuf> {
    validate_directory(destination)?;
    let destination = destination.canonicalize()?;
    if destination.starts_with(source) || source.starts_with(&destination) {
        return Err(TransferError::Overlap);
    }
    writable(&destination)?;
    Ok(destination)
}

impl Locations {
    pub fn new(legacy: PathBuf, executable: &Path, config: PathBuf) -> Result<Self> {
        let mut parent = executable.parent().ok_or(TransferError::InvalidStore)?;
        if parent.ends_with("Contents/MacOS")
            && let Some(bundle) = parent.parent().and_then(Path::parent)
            && bundle
                .extension()
                .is_some_and(|extension| extension == "app")
        {
            parent = bundle.parent().ok_or(TransferError::InvalidStore)?;
        }
        let name = legacy
            .file_name()
            .ok_or(TransferError::InvalidStore)?
            .to_string_lossy();
        let installed = parent.join(format!("{name}-data"));
        Ok(Self {
            legacy,
            installed,
            config,
        })
    }

    fn config_lock(&self) -> Result<File> {
        create_private_dir(self.config.parent().ok_or(TransferError::InvalidStore)?)?;
        lock(&self.config.with_extension("lock"))
    }

    fn read(&self) -> Result<State> {
        if !self.config.symlink_metadata()?.is_file() {
            return Err(TransferError::InvalidStore);
        }
        let state: State = serde_json::from_reader(File::open(&self.config)?)
            .map_err(|_| TransferError::InvalidStore)?;
        if !state.active.is_absolute() {
            return Err(TransferError::InvalidStore);
        }
        Ok(state)
    }

    fn save(&self, state: &State) -> Result<()> {
        let parent = self.config.parent().ok_or(TransferError::InvalidStore)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut file, state)?;
        file.as_file().sync_all()?;
        file.persist(&self.config).map_err(|error| error.error)?;
        filesystem::sync_directory(parent)?;
        Ok(())
    }

    pub fn default_folder(&self) -> Result<PathBuf> {
        if available_directory(&self.installed).is_ok() {
            return Ok(self.installed.clone());
        }
        available_directory(&self.legacy)?;
        Ok(self.legacy.clone())
    }

    pub fn open(&self, pause_agent: impl FnOnce() -> Result<()>) -> Result<OpenedStore> {
        let _config = self.config_lock()?;
        let first = !self.config.try_exists()?;
        let mut fallback = false;
        let mut state = if first {
            let active = if contains_store(&self.legacy)? {
                self.legacy.clone()
            } else {
                let path = self.default_folder()?;
                fallback = path == self.legacy;
                path
            };
            State {
                active,
                previous: None,
                pending: None,
            }
        } else {
            self.read()?
        };
        let changed = state.pending.is_some();
        if changed {
            self.finish(&mut state, pause_agent)?;
        }
        writable(&state.active)?;
        if !contains_store(&state.active)? && !first {
            return Err(TransferError::InvalidStore);
        }
        let paths = store(&state.active);
        DatabaseWriter::open(&paths.database())?;
        if first {
            self.save(&state)?;
        }
        Ok(OpenedStore {
            paths,
            fallback,
            changed,
            previous: state.previous,
        })
    }

    pub fn plan(&self, current: &AppPaths, destination: &Path) -> Result<Change> {
        let destination = separate_destination(&current.root.canonicalize()?, destination)?;
        let copy = empty(&destination)?;
        if !copy {
            database::verify_blobs(&store(&destination))?;
        }
        Ok(Change::Location { destination, copy })
    }

    pub fn schedule(&self, current: &AppPaths, change: Change) -> Result<()> {
        let _config = self.config_lock()?;
        let mut state = self.read()?;
        if state.active != current.root || state.pending.is_some() {
            return Err(TransferError::Busy);
        }
        if !ClipboardQueue::new(current.clone()).is_empty()? {
            return Err(TransferError::Busy);
        }
        match change {
            Change::Location { destination, copy } => {
                state.pending = Some(Pending::Move { destination, copy });
                self.save(&state)
            }
            Change::Restore(prepared) => {
                if prepared.stage.path().parent() != Some(current.root.as_path()) {
                    return Err(TransferError::InvalidStore);
                }
                let stage = transfer::stage_name(&prepared.stage)?;
                state.pending = Some(Pending::Restore {
                    stage,
                    id: Uuid::new_v4(),
                    phase: Phase::Prepare,
                });
                self.save(&state)?;
                let _ = prepared.stage.keep();
                Ok(())
            }
        }
    }

    pub fn recovery_paths(&self) -> (PathBuf, Option<PathBuf>) {
        self.read()
            .map(|state| (state.active, state.previous))
            .unwrap_or_else(|_| (self.legacy.clone(), None))
    }

    pub fn has_pending(&self) -> bool {
        self.read().is_ok_and(|state| state.pending.is_some())
    }

    pub fn recover(&self, selection: Option<&Path>) -> Result<()> {
        let _config = self.config_lock()?;
        let mut state = match self.read() {
            Ok(state) => state,
            Err(error) => {
                let Some(root) = selection else {
                    return Err(error);
                };
                Self::open_selection(root)?;
                return self.save(&State {
                    active: root.to_owned(),
                    previous: None,
                    pending: None,
                });
            }
        };
        let destination = selection
            .map(|root| {
                let source = state
                    .active
                    .canonicalize()
                    .unwrap_or_else(|_| state.active.clone());
                separate_destination(&source, root)
            })
            .transpose()?;
        if let Some(Pending::Restore { stage, id, phase }) = state.pending.clone() {
            self.rollback(&mut state, &stage, id, phase)?;
            if selection.is_none() {
                return Ok(());
            }
        }
        if let Some(Pending::Copying { destination, stage }) = &state.pending {
            transfer::discard_copy(destination, stage)?;
        }
        if let Some(root) = destination {
            Self::open_selection(&root)?;
            state.previous = Some(std::mem::replace(&mut state.active, root));
        } else if state.pending.is_none() {
            return Err(io::Error::other("No pending operation").into());
        }
        state.pending = None;
        self.save(&state)
    }

    fn open_selection(root: &Path) -> Result<()> {
        writable(root)?;
        if !empty(root)? {
            transfer::check_destination(root)?;
        }
        DatabaseWriter::open(&store(root).database())?;
        Ok(())
    }
}
