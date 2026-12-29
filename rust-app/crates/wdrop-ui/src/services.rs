use super::*;
#[path = "drop_mode.rs"]
mod drop_mode;
use async_channel::{Receiver, Sender};
use chrono::{DateTime, Utc};
use gpui::{AsyncApp, FutureExt, WeakEntity, WindowHandle};
use std::time::Duration;
use wdrop_domain::RegisteredPreferenceDefaults;
use wdrop_persistence::{ClipboardQueue, DatabaseWriter, PendingClipboardCapture};
use wdrop_platform::{ClipboardMonitor, ClipboardSnapshot, StatusAction, StatusItem};

#[cfg(test)]
mod tests;

const HISTORY_INTERVAL: Duration = Duration::from_secs(10 * 60);
const STORAGE_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Default)]
pub(super) struct Recorder {
    policy: RegisteredPreferenceDefaults,
    commands: Option<Sender<Command>>,
    manual_pause: bool,
    failed: bool,
}

struct Capture {
    at: DateTime<Utc>,
    snapshot: ClipboardSnapshot,
}

enum Command {
    Reconfigure,
    Save(Capture),
    Retry,
    Drain(Sender<Result<(), String>>),
    Clear {
        since: Option<DateTime<Utc>>,
        reply: Sender<Result<(), String>>,
    },
    Maintain {
        history: bool,
        storage: bool,
    },
}

pub(crate) fn drop_collections(
    database: std::path::PathBuf,
) -> impl Fn() -> Vec<wdrop_platform::DropCollection> {
    move || {
        wdrop_persistence::DatabaseReader::open(&database)
            .and_then(|reader| reader.drop_collections())
            .unwrap_or_default()
            .into_iter()
            .map(|(id, name, color)| (id.into_bytes(), name, color))
            .collect()
    }
}

fn needs_visible_sheet(autostart: bool, tray: bool, shortcut: bool) -> bool {
    autostart && !tray && !shortcut
}

pub(super) fn start(
    handle: WindowHandle<SheetWindow>,
    writable: bool,
    autostart: bool,
    send_to: Option<wdrop_platform::SendToRequest>,
    cx: &mut App,
) {
    let (sender, actions) = async_channel::unbounded();
    let prefs = Platform::clipboard_preferences();
    let chinese = Platform::prefers_simplified_chinese();
    let database = handle
        .read_with(cx, |sheet, _| sheet.database.clone())
        .expect("Sheet window is open during service startup");
    cx.set_global(Runtime(handle));
    if writable && CAPABILITIES.clipboard.available() {
        crate::lan::start(&database, cx);
    }
    let mut installed =
        if CAPABILITIES.tray.available() || CAPABILITIES.global_shortcuts.available() {
            StatusItem::install(chinese, writable, move |action| {
                let _ = sender.try_send(action);
            })
            .map_err(|error| eprintln!("无法启动托盘或全局快捷键：{error}"))
            .ok()
        } else {
            None
        };
    if writable
        && CAPABILITIES.drag_drop.available()
        && let Some(status) = &mut installed
    {
        drop_mode::start(status, handle, database.clone(), chinese, send_to, cx);
    }
    #[cfg(any(windows, target_os = "macos"))]
    if writable
        && CAPABILITIES.updates.available()
        && let Some(requests) = crate::updates::start(&database, installed.as_ref(), cx)
    {
        cx.spawn(async move |cx| {
            while requests.recv().await.is_ok() {
                if handle
                    .update(cx, |sheet, window, cx| {
                        sheet.open_manager(management::Destination::General, window, cx);
                        crate::updates::show_available(cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }
    let _ = handle.update(cx, |sheet, window, cx| {
        sheet.status = installed;
        sheet.writable = writable;
        sheet.apply_preferences(prefs, cx);
        let tray = sheet.status.as_ref().is_some_and(StatusItem::is_visible);
        let shortcut = sheet.status.as_ref().is_some_and(|status| {
            status
                .shortcut_labels()
                .iter()
                .any(|label| !label.is_empty())
        });
        if needs_visible_sheet(autostart, tray, shortcut) {
            sheet.show(Platform::opening_sheet_tab(), window, cx);
        }
    });
    management::start_services(&database, writable, autostart, cx);
    cx.spawn(async move |cx| {
        while let Ok(action) = actions.recv().await {
            let result = handle.update(cx, |sheet, window, cx| match action {
                StatusAction::ToggleSheet if sheet.shown => sheet.hide(window, cx),
                StatusAction::ToggleSheet | StatusAction::OpenSheet => {
                    sheet.show(Platform::opening_sheet_tab(), window, cx)
                }
                StatusAction::OpenShelf => sheet.toggle_tab(Zone::Shelf, window, cx),
                StatusAction::OpenLibrary => sheet.toggle_tab(Zone::Library, window, cx),
                StatusAction::Pause(duration) => sheet.pause(duration, cx),
                StatusAction::Resume => sheet.resume(cx),
                StatusAction::RetrySaving => sheet.retry_pending_saves(),
                StatusAction::DisableAgentAccess => {
                    if sheet.writable {
                        management::disable_agent_access(cx);
                    }
                }
                StatusAction::Quit => cx.quit(),
                StatusAction::OpenManagement => {
                    sheet.open_manager(management::Destination::LastViewed, window, cx)
                }
                StatusAction::OpenSettings => {
                    sheet.open_manager(management::Destination::Settings, window, cx)
                }
                StatusAction::CheckForUpdates => {
                    Platform::check_for_updates();
                }
            });
            if result.is_err() {
                break;
            }
        }
    })
    .detach();
}

/// Services publish status on the GPUI thread, outside AppKit menu tracking.
pub(crate) fn with_status(cx: &App, update: impl FnOnce(&StatusItem, bool)) {
    if let Some(runtime) = cx.try_global::<Runtime>() {
        let _ = runtime.0.read_with(cx, |sheet, _| {
            if let Some(item) = &sheet.status {
                update(item, sheet.chinese);
            }
        });
    }
}

impl SheetWindow {
    fn toggle_tab(&mut self, tab: Zone, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shown {
            self.show(tab, window, cx);
        } else if self.browse.scope.zone() == tab {
            self.hide(window, cx);
        } else {
            self.choose(Choice::View(tab.into()), cx);
        }
    }

    pub(super) fn apply_preferences(
        &mut self,
        policy: RegisteredPreferenceDefaults,
        cx: &mut Context<Self>,
    ) {
        if !self.writable {
            if let Some(status) = &self.status {
                status.set_recording(false);
            }
            return;
        }
        if CAPABILITIES.clipboard.available() && policy.records_clipboard && self.monitor.is_none()
        {
            let monitor = match self.pasteboard.clone() {
                Some(board) => ClipboardMonitor::on_pasteboard(board),
                None => ClipboardMonitor::new(),
            };
            match monitor {
                Ok(monitor) => self.monitor = Some(monitor),
                Err(error) => {
                    eprintln!("Cannot start recording: {error}");
                    self.show_notice("Unavailable", cx);
                }
            }
        }
        if let Some(monitor) = &mut self.monitor {
            monitor.apply_preferences(&policy);
        }
        if let Some(status) = &self.status {
            status.set_recording(policy.records_clipboard && self.monitor.is_some());
        }

        let starting = self.capture_task.is_none();
        let previous = &self.recorder.policy;
        let history = starting
            || previous.clipboard_retention_days != policy.clipboard_retention_days
            || previous.clipboard_sensitive_retention_hours
                != policy.clipboard_sensitive_retention_hours
            || previous.clipboard_maximum_item_count != policy.clipboard_maximum_item_count
            || previous.clipboard_maximum_total_size_mb != policy.clipboard_maximum_total_size_mb;
        let storage = starting
            || previous.shelf_idle_days != policy.shelf_idle_days
            || previous.recently_deleted_days != policy.recently_deleted_days;
        self.recorder.policy = policy;
        let commands = self.capture_worker(cx);
        let command = if history || storage {
            Command::Maintain { history, storage }
        } else {
            Command::Reconfigure
        };
        let _ = commands.try_send(command);
        cx.notify();
    }

    #[cfg(all(feature = "native-smoke", target_os = "macos"))]
    pub(super) fn start_monitor(
        &mut self,
        monitor: ClipboardMonitor,
        policy: RegisteredPreferenceDefaults,
        cx: &mut Context<Self>,
    ) {
        self.monitor = Some(monitor);
        self.apply_preferences(policy, cx);
    }

    pub(super) fn pending_save_failure(&self) -> bool {
        self.recorder.failed
    }

    pub(super) fn retry_pending_saves(&self) {
        if self.writable
            && self.recorder.failed
            && let Some(commands) = &self.recorder.commands
        {
            let _ = commands.try_send(Command::Retry);
        }
    }

    pub(super) fn drain_recorder(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Receiver<Result<(), String>> {
        let (reply, result) = async_channel::bounded(1);
        let _ = self.capture_worker(cx).try_send(Command::Drain(reply));
        result
    }

    pub(super) fn manually_paused(&self) -> bool {
        self.recorder.manual_pause
    }

    pub(super) fn pause(&mut self, duration: Option<Duration>, cx: &mut Context<Self>) {
        if let Some(status) = &self.status {
            status.set_pause_duration(duration);
        }
        self.recorder.manual_pause = true;
        self.resume_task = duration.map(|delay| {
            cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(delay).await;
                let _ = weak.update(cx, |sheet, cx| {
                    sheet.recorder.manual_pause = false;
                    sheet.update_pause(cx);
                });
            })
        });
        self.update_pause(cx);
    }

    pub(super) fn resume(&mut self, cx: &mut Context<Self>) {
        self.resume_task = None;
        self.recorder.manual_pause = false;
        self.update_pause(cx);
    }

    fn update_pause(&mut self, cx: &mut Context<Self>) {
        let paused = self.recorder.manual_pause || self.recorder.failed;
        if self.paused && !paused {
            if let Some(monitor) = &mut self.monitor {
                monitor.reset();
            }
            if let Some(commands) = &self.recorder.commands {
                let _ = commands.try_send(Command::Reconfigure);
            }
        }
        self.paused = paused;
        if let Some(status) = &self.status {
            status.set_recording_state(self.recorder.manual_pause, self.recorder.failed);
        }
        cx.notify();
    }

    pub(super) fn clear_history(
        &mut self,
        since: Option<DateTime<Utc>>,
        cx: &mut Context<Self>,
    ) -> Receiver<Result<(), String>> {
        let (reply, result) = async_channel::bounded(1);
        if !self.writable {
            let _ = reply.try_send(Err("This database is open read-only.".into()));
        } else {
            let _ = self
                .capture_worker(cx)
                .try_send(Command::Clear { since, reply });
        }
        result
    }

    fn capture_worker(&mut self, cx: &mut Context<Self>) -> Sender<Command> {
        if self.capture_task.is_some()
            && let Some(commands) = &self.recorder.commands
        {
            return commands.clone();
        }
        let (commands, receiver) = async_channel::unbounded();
        let _ = commands.try_send(Command::Retry);
        self.recorder.commands = Some(commands.clone());
        self.capture_task = Some(cx.spawn(async move |weak, cx| {
            run_recorder(weak, receiver, cx).await;
        }));
        let scheduler = commands.clone();
        self.maintenance_task = Some(cx.spawn(async move |_, cx| {
            let clock = cx.background_executor();
            let mut next_storage = clock.now() + STORAGE_INTERVAL;
            loop {
                clock.timer(HISTORY_INTERVAL).await;
                let storage = clock.now() >= next_storage;
                if storage {
                    next_storage = clock.now() + STORAGE_INTERVAL;
                }
                if scheduler
                    .try_send(Command::Maintain {
                        history: true,
                        storage,
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
        commands
    }

    fn poll_interval(&self) -> Option<Duration> {
        if self.writable && self.recorder.policy.records_clipboard && !self.paused {
            self.monitor.as_ref().map(ClipboardMonitor::interval)
        } else {
            None
        }
    }

    fn set_save_failure(&mut self, failed: bool, cx: &mut Context<Self>) {
        self.recorder.failed = failed;
        self.update_pause(cx);
    }
}

// Recovery, capture and management commands use the same worker. Once a clear
// returns, neither a queued retry nor a restart can restore a discarded copy.
async fn run_recorder(
    weak: WeakEntity<SheetWindow>,
    commands: Receiver<Command>,
    cx: &mut AsyncApp,
) {
    let Ok(Some(root)) = weak.read_with(cx, |sheet, _| {
        sheet.database.parent().map(std::path::Path::to_owned)
    }) else {
        return;
    };
    let queue = ClipboardQueue::new(AppPaths { root });
    while let Ok(interval) = weak.read_with(cx, |sheet, _| sheet.poll_interval()) {
        let received = match interval {
            Some(delay) => {
                commands
                    .recv()
                    .with_timeout(delay, cx.background_executor())
                    .await
            }
            None => Ok(commands.recv().await),
        };
        let command = match received {
            Ok(Ok(command)) => command,
            Ok(Err(_)) => break,
            Err(_) => {
                let Ok(Some(copy)) = weak.update(cx, |sheet, _| {
                    sheet.poll_interval()?;
                    Some(Capture {
                        at: Utc::now(),
                        snapshot: sheet.monitor.as_mut()?.poll()?,
                    })
                }) else {
                    continue;
                };
                Command::Save(copy)
            }
        };
        let Ok(Some((path, policy))) = weak.read_with(cx, |sheet, _| {
            sheet
                .writable
                .then(|| (sheet.database.clone(), sheet.recorder.policy.clone()))
        }) else {
            break;
        };
        let queue = queue.clone();
        let drain = match command {
            Command::Save(copy) => {
                let snapshot = copy.snapshot;
                let allow_external_processing = snapshot.allow_external_processing;
                if let Err(error) = queue.enqueue(PendingClipboardCapture {
                    capture_id: uuid::Uuid::new_v4(),
                    captured_at: copy.at,
                    formats: snapshot.formats,
                    file_paths: snapshot.file_paths,
                    source_app: snapshot.source_app,
                    source_app_name: snapshot.source_app_name,
                    allow_external_processing,
                }) {
                    eprintln!("Invalid Clipboard capture: {error}");
                    continue;
                }
                None
            }
            Command::Retry => None,
            Command::Drain(reply) => Some(reply),
            Command::Clear { since, reply } => {
                let result = cx
                    .background_spawn(async move {
                        DatabaseWriter::open(&path)?.clear_clipboard_history(since)?;
                        queue.is_empty()
                    })
                    .await;
                if let Ok(discarded) = result {
                    let _ = weak.update(cx, |sheet, cx| {
                        if discarded {
                            sheet.set_save_failure(false, cx);
                        }
                        // Skip pasteboard changes made before or during the clear.
                        if let Some(monitor) = &mut sheet.monitor {
                            monitor.reset();
                        }
                        if sheet.shown {
                            sheet.refresh(!sheet.loading, cx);
                        }
                    });
                }
                let _ = reply.try_send(result.map(|_| ()).map_err(|error| error.to_string()));
                continue;
            }
            Command::Maintain { history, storage } => {
                let (changed, empty) = cx
                    .background_spawn(async move {
                        let empty = history
                            && match queue
                                .prune(&policy, Utc::now())
                                .and_then(|_| queue.is_empty())
                            {
                                Ok(empty) => empty,
                                Err(error) => {
                                    eprintln!("Pending Clipboard cleanup failed: {error}");
                                    false
                                }
                            };
                        (maintain(&path, &policy, history, storage), empty)
                    })
                    .await;
                if changed || empty {
                    let _ = weak.update(cx, |sheet, cx| {
                        if empty && sheet.pending_save_failure() {
                            sheet.set_save_failure(false, cx);
                        }
                        if changed && sheet.shown {
                            sheet.refresh(!sheet.loading, cx);
                        }
                    });
                }
                continue;
            }
            Command::Reconfigure => continue,
        };
        let result = cx
            .background_spawn(async move { queue.flush(&policy, Utc::now()) })
            .await;
        if let Err(error) = &result {
            eprintln!("Clipboard save failed: {error}");
        }
        let _ = weak.update(cx, |sheet, cx| {
            if result.is_err() != sheet.pending_save_failure() {
                sheet.set_save_failure(result.is_err(), cx);
            }
            if sheet.shown {
                sheet.refresh(!sheet.loading, cx);
            }
        });
        if let Some(reply) = drain {
            let _ = reply.try_send(result.map_err(|error| error.to_string()));
        }
    }
}

fn maintain(
    path: &std::path::Path,
    policy: &RegisteredPreferenceDefaults,
    history: bool,
    storage: bool,
) -> bool {
    let db = match DatabaseWriter::open(path) {
        Ok(db) => db,
        Err(error) => {
            eprintln!("Cannot open database for cleanup: {error}");
            return false;
        }
    };
    let trimmed = history && trim_history(&db, policy);
    if storage
        && let Err(error) = db.clean_storage(policy.shelf_idle_days, policy.recently_deleted_days)
    {
        eprintln!("Storage cleanup failed: {error}");
    }
    // Storage cleanup can commit deletes even if later filesystem work fails.
    trimmed || storage
}

fn trim_history(db: &DatabaseWriter, policy: &RegisteredPreferenceDefaults) -> bool {
    match db.trim_clipboard_history(policy, Utc::now()) {
        Ok(removed) => removed > 0,
        Err(error) => {
            eprintln!("Clipboard cleanup failed: {error}");
            false
        }
    }
}
