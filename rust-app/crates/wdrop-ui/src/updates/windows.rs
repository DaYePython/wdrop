use gpui::{App, AppContext, Entity};
use gpui_updater::{
    Artifact, CodeSigning, DriverEvent, DriverEvents, EngineConfig, Error, GitHubSource, Release,
    UpdateDriver, UpdateEngine, UpdateError, UpdateStatus, Updater, Verification, Version,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use wdrop_persistence::UpdateFileOperationLock;
use wdrop_platform::{Platform, UpdateAgentGuard};

const INSTALLER_SUFFIX: &str = "-windows-x64-setup.exe";

pub(super) fn create(
    database: &Path,
    owner: &str,
    repo: &str,
    version: Version,
    cx: &mut App,
) -> Option<Entity<Updater>> {
    let source = GitHubSource::new(owner, repo)
        // Request the release list so an empty repository is distinct from a missing one.
        .delta_history(1)
        .asset_contains(INSTALLER_SUFFIX)
        .with_checksums("SHA256SUMS");
    let mut config = EngineConfig::new(version).verification(Verification::Checksum);
    if let Some(publisher) = option_env!("WDROP_UPDATE_PUBLISHER").filter(|s| !s.is_empty()) {
        config = config.code_signing(CodeSigning::Publisher(publisher.into()));
    }
    let engine = UpdateEngine::new(source, config);
    engine.remove_leftovers();
    let driver = WindowsUpdateDriver {
        engine: Arc::new(engine),
        root: database.parent()?.to_owned(),
        events: None,
        state: Arc::default(),
    };
    Some(cx.new(|cx| Updater::with_driver(driver, cx)))
}

struct WindowsUpdateDriver {
    engine: Arc<UpdateEngine<GitHubSource>>,
    root: PathBuf,
    events: Option<DriverEvents>,
    state: Arc<Mutex<WindowsUpdateState>>,
}

#[derive(Default)]
struct WindowsUpdateState {
    available: Option<Release>,
    handoff: Option<InstallHandoff>,
    busy: bool,
}

// Keep both guards until Setup starts. On failure, unlock files before resuming Agent.
struct InstallHandoff {
    installer: Artifact,
    _files: UpdateFileOperationLock,
    _agent: UpdateAgentGuard,
}

impl UpdateDriver for WindowsUpdateDriver {
    fn start(&mut self, events: DriverEvents) {
        self.events = Some(events);
    }

    fn check(&mut self) {
        let Some(events) = self.events.clone() else {
            return;
        };
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.busy || state.handoff.is_some() {
            return;
        }
        state.busy = true;
        drop(state);
        events.emit(DriverEvent::Checking);
        let engine = self.engine.clone();
        let state = self.state.clone();
        std::thread::spawn(move || {
            let result = match engine.check() {
                // gpui-updater 0.4.4 returns this when there are no stable, published releases.
                Err(Error::Parse(message)) if message == "repository has no releases" => Ok(None),
                Ok(Some(release))
                    if !release.version.pre.is_empty()
                        || release
                            .version
                            .cmp_precedence(engine.current_version())
                            .is_le() =>
                {
                    Ok(None)
                }
                result => result,
            };
            let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
            state.busy = false;
            match result {
                Ok(Some(release)) => {
                    state.available = Some(release.clone());
                    events.emit(DriverEvent::Found(release));
                }
                Ok(None) => {
                    state.available = None;
                    events.emit(DriverEvent::UpToDate);
                }
                Err(error) => events.emit(DriverEvent::Failed(error.into())),
            }
        });
    }

    fn install(&mut self) {
        let Some(events) = self.events.clone() else {
            return;
        };
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.busy || state.handoff.is_some() {
            return;
        }
        let Some(release) = state.available.clone() else {
            return;
        };
        state.busy = true;
        drop(state);
        let engine = self.engine.clone();
        let state = self.state.clone();
        let root = self.root.clone();
        events.emit(DriverEvent::Downloading {
            downloaded: 0,
            total: None,
        });
        std::thread::spawn(move || {
            let result = stage_installer(&engine, &root, &release, &events);
            let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
            state.busy = false;
            match result {
                Ok(handoff) => {
                    state.handoff = Some(handoff);
                    events.emit(DriverEvent::ReadyToRelaunch(release.version));
                }
                Err(error) => events.emit(DriverEvent::Failed(error.into())),
            }
        });
    }

    fn relaunch(&mut self) {
        let Some(events) = &self.events else { return };
        let handoff = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .handoff
            .take();
        let Some(handoff) = handoff else { return };
        // The engine's EXE installer replaces the running file. Our setup program
        // installs both binaries and relaunches wdrop after a successful upgrade.
        match std::process::Command::new(handoff.installer.path())
            .args(["/SILENT", "/NORESTART"])
            .env("WDROP_UPDATE_RESTART", "1")
            .spawn()
        {
            Ok(_) => std::process::exit(0),
            Err(error) => {
                drop(handoff);
                events.emit(DriverEvent::Failed(UpdateError::new(
                    gpui_updater::ErrorKind::Install,
                    format!("Could not start the wdrop installer: {error}"),
                )));
            }
        }
    }
}

fn stage_installer(
    engine: &UpdateEngine<GitHubSource>,
    root: &Path,
    release: &Release,
    events: &DriverEvents,
) -> Result<InstallHandoff, Error> {
    if !release.asset.name.ends_with(INSTALLER_SUFFIX) {
        return Err(Error::Payload("Expected the Windows x64 installer".into()));
    }
    let installer = engine.download(release, |downloaded, total| {
        events.emit(DriverEvent::Downloading { downloaded, total });
    })?;
    events.emit(DriverEvent::Installing);
    let agent = Platform::suspend_agent_for_update().map_err(Error::Install)?;
    let files = UpdateFileOperationLock::wait(root)?;
    Ok(InstallHandoff {
        installer,
        _files: files,
        _agent: agent,
    })
}

pub(super) fn update_status(updater: Entity<Updater>, cx: &mut App) {
    let status = updater.read(cx).status().clone();
    if matches!(status, UpdateStatus::Staged(_)) {
        updater.update(cx, Updater::restart);
        return;
    }
    if let UpdateStatus::Available(version) = status {
        let body = updater
            .read(cx)
            .available()
            .and_then(|release| release.notes.clone())
            .filter(|notes| notes.trim() != format!("wdrop {version}"));
        let entry = super::ReleaseNotes {
            version,
            body: body.unwrap_or_default(),
            #[cfg(test)]
            mac_tag: None,
        };
        let runtime = cx.global_mut::<super::UpdateRuntime>();
        runtime.found(entry);
        super::load_history(cx);
    } else {
        cx.global_mut::<super::UpdateRuntime>().set_status(status);
    }
    cx.refresh_windows();
}
