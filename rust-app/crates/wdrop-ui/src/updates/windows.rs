use super::{App, AppContext, Entity, Path, UpdateRuntime, Updater};
use gpui_updater::{
    Artifact, CodeSigning, DriverEvent, DriverEvents, EngineConfig, Error, GitHubSource, Release,
    UpdateDriver, UpdateEngine, UpdateError, UpdateStatus, Verification, Version,
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use wdrop_persistence::UpdateFileOperationLock;
use wdrop_platform::{Platform, UpdateAgentGuard};

const AUTOMATIC_UPDATES: &str = "updates.automaticallyChecks";
const SKIPPED_UPDATE: &str = "updates.skippedVersion";
const CHECK_INTERVAL: Duration = Duration::from_secs(2 * 60 * 60);
const INSTALLER_SUFFIX: &str = "-windows-x64-setup.exe";

pub(crate) fn create(database: &Path, cx: &mut App) -> Option<Entity<Updater>> {
    let (owner, repo) = option_env!("WDROP_UPDATE_REPOSITORY")?.split_once('/')?;
    let source = GitHubSource::new(owner, repo)
        // Request the release list so an empty repository is distinct from a missing one.
        .delta_history(1)
        .asset_contains(INSTALLER_SUFFIX)
        .with_checksums("SHA256SUMS");
    let version = option_env!("WDROP_UPDATE_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"));
    let mut config =
        EngineConfig::new(Version::parse(version).ok()?).verification(Verification::Checksum);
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

pub(super) struct Preferences {
    automatic: bool,
    skipped_version: String,
    manual_check: bool,
    prompt_open: bool,
}

impl Preferences {
    pub(super) fn load() -> Self {
        Self {
            automatic: Platform::preference_bool(AUTOMATIC_UPDATES, true),
            skipped_version: Platform::preference_string(SKIPPED_UPDATE, ""),
            manual_check: false,
            prompt_open: false,
        }
    }
}

pub(super) fn update_status(updater: Entity<Updater>, cx: &mut App) {
    let status = updater.read(cx).status().clone();
    let state = &mut cx.global_mut::<UpdateRuntime>().state;
    match status {
        UpdateStatus::Available(version) => {
            state.prompt_open = state.manual_check;
            state.manual_check = false;
            Platform::set_update_available(
                state.prompt_open || version.to_string() != state.skipped_version,
            );
        }
        UpdateStatus::UpToDate => {
            state.manual_check = false;
            state.prompt_open = false;
            Platform::set_update_available(false);
        }
        UpdateStatus::Errored(_) => {
            state.manual_check = false;
            state.prompt_open = false;
        }
        UpdateStatus::Staged(_) => updater.update(cx, Updater::restart),
        _ => {}
    }
}

pub(super) fn schedule(updater: Entity<Updater>, cx: &mut App) {
    if automatic(cx) {
        updater.update(cx, Updater::check);
    }
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(CHECK_INTERVAL).await;
            if cx
                .update(|cx| {
                    if automatic(cx) && !prompt_open(cx) {
                        updater.update(cx, Updater::check);
                    }
                })
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}

pub(crate) fn status(cx: &App) -> Option<UpdateStatus> {
    cx.try_global::<UpdateRuntime>()
        .map(|runtime| runtime._updater.read(cx).status().clone())
}

pub(crate) fn automatic(cx: &App) -> bool {
    cx.try_global::<UpdateRuntime>()
        .is_some_and(|runtime| runtime.state.automatic)
}

pub(crate) fn prompt_open(cx: &App) -> bool {
    cx.try_global::<UpdateRuntime>()
        .is_some_and(|runtime| runtime.state.prompt_open)
}

pub(crate) fn check_manually(cx: &mut App) {
    let Some(status) = status(cx) else { return };
    let runtime = cx.global_mut::<UpdateRuntime>();
    match status {
        UpdateStatus::Available(_) if Platform::update_available() => {
            runtime.state.prompt_open = true;
        }
        UpdateStatus::Checking => runtime.state.manual_check = true,
        _ if !status.is_busy() => {
            runtime.state.manual_check = true;
            let updater = runtime._updater.clone();
            updater.update(cx, Updater::check);
        }
        _ => return,
    }
    cx.refresh_windows();
}

pub(crate) fn install(cx: &mut App) {
    let runtime = cx.global_mut::<UpdateRuntime>();
    runtime.state.prompt_open = false;
    let updater = runtime._updater.clone();
    updater.update(cx, Updater::download_and_install);
}

pub(crate) fn remind_later(cx: &mut App) {
    let state = &mut cx.global_mut::<UpdateRuntime>().state;
    state.prompt_open = false;
    if !state.skipped_version.is_empty() {
        state.skipped_version.clear();
        Platform::set_preference_string(SKIPPED_UPDATE, "");
    }
    cx.refresh_windows();
}

pub(crate) fn skip(cx: &mut App) {
    if let Some(UpdateStatus::Available(version)) = status(cx) {
        let state = &mut cx.global_mut::<UpdateRuntime>().state;
        state.skipped_version = version.to_string();
        state.prompt_open = false;
        Platform::set_preference_string(SKIPPED_UPDATE, &state.skipped_version);
        Platform::set_update_available(false);
        cx.refresh_windows();
    }
}

pub(crate) fn set_automatic(cx: &mut App, enabled: bool) {
    Platform::set_preference_bool(AUTOMATIC_UPDATES, enabled);
    let runtime = cx.global_mut::<UpdateRuntime>();
    runtime.state.automatic = enabled;
    if enabled && !runtime.state.prompt_open {
        let updater = runtime._updater.clone();
        updater.update(cx, Updater::check);
    }
    cx.refresh_windows();
}
