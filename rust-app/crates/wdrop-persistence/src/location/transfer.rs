use super::*;
use tempfile::TempDir;

const LIVE_FILES: &[&str] = &[
    "wdrop.sqlite-wal",
    "wdrop.sqlite-shm",
    "wdrop.sqlite-journal",
    "lan.sqlite",
    "lan.sqlite-wal",
    "lan.sqlite-shm",
    "lan.sqlite-journal",
    "lan.identity",
    "blobs",
    "thumbnails",
    "clipboard-pending",
    "wdrop.sqlite",
];

pub(super) fn stage_name(stage: &TempDir) -> Result<String> {
    stage
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
        .ok_or(TransferError::InvalidStore)
}

fn staging(root: &Path, name: &str) -> Result<AppPaths> {
    if !name.starts_with('.') || !name.ends_with(".writing") || name.contains(['/', '\\', ':']) {
        return Err(TransferError::InvalidStore);
    }
    let paths = store(&root.join(name));
    validate_directory(&paths.root)?;
    Ok(paths)
}

pub(super) fn discard_copy(root: &Path, name: &str) -> Result<()> {
    if root.join(name).try_exists()? {
        let stage = staging(root, name)?;
        fs::remove_dir_all(stage.root)?;
    }
    Ok(())
}

fn move_entries(from: &Path, to: &Path, names: &[&str]) -> Result<()> {
    for name in names {
        let source = from.join(name);
        if source.is_symlink() {
            return Err(TransferError::InvalidStore);
        }
        if source.try_exists()? {
            filesystem::rename_exclusive(&source, &to.join(name))?;
            filesystem::sync_directory(to)?;
            filesystem::sync_directory(from)?;
        }
    }
    Ok(())
}

fn copy_tree(source: &Path, target: &Path) -> Result<()> {
    let mut stack = vec![(source.to_owned(), target.to_owned())];
    while let Some((from, to)) = stack.pop() {
        let kind = from.symlink_metadata()?.file_type();
        if kind.is_dir() {
            create_private_dir(&to)?;
            for entry in fs::read_dir(from)? {
                let entry = entry?;
                stack.push((entry.path(), to.join(entry.file_name())));
            }
        } else if kind.is_file() {
            filesystem::copy(&from, &to)?;
            #[cfg(unix)]
            File::open(to)?.sync_all()?;
        } else {
            return Err(TransferError::InvalidStore);
        }
    }
    Ok(())
}

fn copy_library(source: &AppPaths, stage: &AppPaths) -> Result<()> {
    database::snapshot(&source.database(), &stage.database())?;
    if source.blobs().try_exists()? {
        copy_tree(&source.blobs(), &stage.blobs())?;
    }
    database::verify_blobs(stage)?;
    Ok(())
}

fn copy_local(source: &AppPaths, stage: &AppPaths) -> Result<()> {
    copy_library(source, stage)?;
    for name in ["backups", "SetAside", "lan.identity"] {
        let path = source.root.join(name);
        if path.try_exists()? {
            copy_tree(&path, &stage.root.join(name))?;
        }
    }
    let lan = source.root.join("lan.sqlite");
    if lan.try_exists()? {
        database::snapshot(&lan, &stage.root.join("lan.sqlite"))?;
    }
    filesystem::sync_directory(&stage.root)?;
    Ok(())
}

fn exclusive(root: &Path) -> Result<(File, File)> {
    validate_directory(root)?;
    let operations = lock(&root.join(".file-operations.lock"))?;
    let writers = lock(&root.join(".store.lock"))?;
    Ok((operations, writers))
}

pub(super) fn check_destination(root: &Path) -> Result<()> {
    let paths = store(root);
    if !paths.database().is_file() {
        return Err(TransferError::InvalidStore);
    }
    let _exclusive = exclusive(root)?;
    database::verify_blobs(&paths)
}

impl Locations {
    pub fn prepare_rollback(&self, current: &AppPaths) -> Result<Change> {
        let state = self.read()?;
        let previous = state.previous.ok_or(TransferError::InvalidStore)?;
        if !store(&previous).database().is_file() {
            return Err(TransferError::InvalidStore);
        }
        if previous.parent() != Some(current.set_aside().as_path()) {
            return self.plan(current, &previous);
        }
        let _exclusive = exclusive(&previous)?;
        let stage = filesystem::pending::temporary_directory(&current.root)?;
        let paths = store(stage.path());
        copy_library(&store(&previous), &paths)?;
        let db = database::reader(&paths.database())?;
        let items: i64 = db.query_row(
            "SELECT count(*) FROM item WHERE parentRowID IS NULL",
            [],
            |row| row.get(0),
        )?;
        let summary = crate::backup::Summary {
            created: previous.metadata()?.modified()?.into(),
            items: items as u64,
            bytes: paths.database().metadata()?.len(),
        };
        Ok(Change::Restore(PreparedRestore { stage, summary }))
    }

    pub(super) fn finish(
        &self,
        state: &mut State,
        pause_agent: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let source = store(&state.active);
        if let Some(Pending::Copying { destination, stage }) = state.pending.clone() {
            discard_copy(&destination, &stage)?;
            state.pending = Some(Pending::Move {
                destination,
                copy: true,
            });
            self.save(state)?;
        }
        let pending = state.pending.clone().ok_or(TransferError::InvalidStore)?;
        if matches!(
            pending,
            Pending::Move { .. }
                | Pending::Restore {
                    phase: Phase::Prepare,
                    ..
                }
        ) {
            validate_directory(&source.root)?;
            if !contains_store(&source.root)? {
                return Err(TransferError::InvalidStore);
            }
            DatabaseWriter::open(&source.database())?;
            if !ClipboardQueue::new(source.clone()).is_empty()? {
                return Err(TransferError::Busy);
            }
        }
        let _exclusive = exclusive(&source.root)?;
        match pending {
            Pending::Move { destination, copy } => {
                let destination = separate_destination(&source.root.canonicalize()?, &destination)?;
                if empty(&destination)? != copy {
                    return Err(TransferError::InvalidStore);
                }
                if copy {
                    let temp = filesystem::pending::temporary_directory(&destination)?;
                    let stage = stage_name(&temp)?;
                    state.pending = Some(Pending::Copying {
                        destination: destination.clone(),
                        stage: stage.clone(),
                    });
                    self.save(state)?;
                    copy_local(&source, &store(temp.path()))?;
                    state.pending = Some(Pending::Publish {
                        destination: destination.clone(),
                        stage: stage.clone(),
                    });
                    self.save(state)?;
                    let _ = temp.keep();
                    self.publish(state, destination, &stage)?;
                } else {
                    check_destination(&destination)?;
                    self.activate(state, destination)?;
                }
            }
            Pending::Copying { .. } => return Err(TransferError::InvalidStore),
            Pending::Publish { destination, stage } => self.publish(state, destination, &stage)?,
            Pending::Restore { stage, id, phase } => {
                if matches!(phase, Phase::Returning | Phase::Reverting) {
                    self.revert_files(state, &stage, id, phase)?;
                } else {
                    self.restore(state, &stage, id, phase, pause_agent)?;
                }
            }
        }
        Ok(())
    }

    fn activate(&self, state: &mut State, destination: PathBuf) -> Result<()> {
        DatabaseWriter::open(&store(&destination).database())?;
        state.previous = Some(std::mem::replace(&mut state.active, destination));
        state.pending = None;
        self.save(state)
    }

    fn publish(&self, state: &mut State, destination: PathBuf, name: &str) -> Result<()> {
        writable(&destination)?;
        let stage = staging(&destination, name)?;
        let exclusive = exclusive(&destination)?;
        move_entries(&stage.root, &destination, &["backups", "SetAside"])?;
        move_entries(&stage.root, &destination, LIVE_FILES)?;
        database::verify_blobs(&store(&destination))?;
        drop(exclusive);
        self.activate(state, destination)?;
        let _ = fs::remove_dir(stage.root);
        Ok(())
    }

    fn phase(&self, state: &mut State, phase: Phase) -> Result<()> {
        let Some(Pending::Restore { phase: saved, .. }) = &mut state.pending else {
            return Err(TransferError::InvalidStore);
        };
        *saved = phase;
        self.save(state)
    }

    fn restore(
        &self,
        state: &mut State,
        name: &str,
        id: Uuid,
        phase: Phase,
        pause_agent: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let live = store(&state.active);
        let stage = staging(&live.root, name)?;
        lifecycle::ensure_directory(&live.set_aside())?;
        let old = live.set_aside().join(format!("restore-{id}"));
        lifecycle::ensure_directory(&old)?;
        if phase == Phase::Prepare {
            database::verify_blobs(&stage)?;
            database::preserve_local(&live, &stage)?;
            let identity = live.root.join("lan.identity");
            if identity.try_exists()? {
                let saved = stage.root.join("lan.identity");
                if saved.try_exists()? {
                    fs::remove_file(saved)?;
                }
                copy_tree(&identity, &stage.root.join("lan.identity"))?;
            }
            filesystem::sync_directory(&stage.root)?;
            self.phase(state, Phase::Saving)?;
        }
        if phase != Phase::Installing {
            move_entries(&live.root, &old, LIVE_FILES)?;
            self.phase(state, Phase::Installing)?;
        }
        move_entries(&stage.root, &live.root, LIVE_FILES)?;
        database::verify_blobs(&live)?;
        pause_agent()?;
        state.previous = Some(old);
        state.pending = None;
        self.save(state)?;
        let _ = fs::remove_dir(stage.root);
        Ok(())
    }

    pub(super) fn rollback(
        &self,
        state: &mut State,
        name: &str,
        id: Uuid,
        phase: Phase,
    ) -> Result<()> {
        let _exclusive = exclusive(&state.active)?;
        self.revert_files(state, name, id, phase)
    }

    fn revert_files(&self, state: &mut State, name: &str, id: Uuid, phase: Phase) -> Result<()> {
        let live = store(&state.active);
        let old = live.set_aside().join(format!("restore-{id}"));
        if matches!(phase, Phase::Installing | Phase::Returning) {
            let stage = staging(&live.root, name)?;
            self.phase(state, Phase::Returning)?;
            move_entries(&live.root, &stage.root, LIVE_FILES)?;
        }
        if phase != Phase::Prepare {
            validate_directory(&old)?;
            self.phase(state, Phase::Reverting)?;
            move_entries(&old, &live.root, LIVE_FILES)?;
        }
        database::verify_blobs(&live)?;
        state.pending = None;
        self.save(state)?;
        if let Ok(stage) = staging(&live.root, name) {
            let _ = fs::remove_dir_all(stage.root);
        }
        Ok(())
    }
}
