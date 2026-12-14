use super::*;
use async_channel::{Receiver, Sender};
use chrono::{DateTime, TimeDelta, Utc};
use gpui::{AsyncApp, FutureExt, WeakEntity, WindowHandle};
use std::time::Duration;
use wdrop_domain::{RegisteredPreferenceDefaults, contains_sensitive_content};
use wdrop_persistence::{DatabaseWriter, PersistenceError};
use wdrop_platform_macos::{ClipboardMonitor, ClipboardSnapshot, StatusAction, StatusItem};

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

impl Capture {
    fn expired(&self, policy: &RegisteredPreferenceDefaults) -> bool {
        let age = Utc::now() - self.at;
        let exceeded = |limit: TimeDelta| limit > TimeDelta::zero() && age > limit;
        if TimeDelta::try_days(policy.clipboard_retention_days).is_some_and(exceeded) {
            return true;
        }
        TimeDelta::try_hours(policy.clipboard_sensitive_retention_hours).is_some_and(exceeded)
            && self.snapshot.formats.iter().any(|format| {
                matches!(
                    format.type_id.as_str(),
                    "public.utf8-plain-text" | "public.plain-text" | "public.url"
                ) && std::str::from_utf8(&format.data)
                    .is_ok_and(|text| contains_sensitive_content(text.trim()))
            })
    }
}

enum Command {
    Reconfigure,
    Save(Capture),
    Retry,
    Clear {
        since: Option<DateTime<Utc>>,
        reply: Sender<Result<(), String>>,
    },
    Maintain {
        history: bool,
        storage: bool,
    },
}

pub(super) fn start(handle: WindowHandle<SheetWindow>, writable: bool, cx: &mut App) {
    let (sender, actions) = async_channel::unbounded();
    let prefs = Mac::clipboard_preferences();
    let chinese = Mac::prefers_simplified_chinese();
    let database = handle
        .read_with(cx, |sheet, _| sheet.database.clone())
        .expect("Sheet window is open during service startup");
    cx.set_global(Runtime(handle));
    management::start_services(&database, writable, cx);
    let installed = StatusItem::install(chinese, writable, move |action| {
        let _ = sender.try_send(action);
    });
    let _ = handle.update(cx, |sheet, _, cx| {
        match installed {
            Ok(status) => sheet.status = Some(status),
            Err(error) => eprintln!("Unable to start menu bar integration: {error}"),
        }
        sheet.writable = writable;
        sheet.apply_preferences(prefs, cx);
    });
    cx.spawn(async move |cx| {
        while let Ok(action) = actions.recv().await {
            let result = handle.update(cx, |sheet, window, cx| match action {
                StatusAction::ToggleSheet if sheet.shown => sheet.hide(window, cx),
                StatusAction::ToggleSheet | StatusAction::OpenSheet => {
                    sheet.show(Mac::opening_sheet_tab(), window, cx)
                }
                StatusAction::OpenShelf => sheet.toggle_tab(Zone::Shelf, window, cx),
                StatusAction::OpenLibrary => sheet.toggle_tab(Zone::Library, window, cx),
                StatusAction::Pause(duration) => sheet.pause(duration, cx),
                StatusAction::Resume => sheet.resume(cx),
                StatusAction::Quit => cx.quit(),
                StatusAction::OpenManagement => {
                    sheet.open_manager(management::Destination::LastViewed, window, cx)
                }
                StatusAction::OpenSettings => {
                    sheet.open_manager(management::Destination::Settings, window, cx)
                }
            });
            if result.is_err() {
                break;
            }
        }
    })
    .detach();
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
        if policy.records_clipboard && self.monitor.is_none() {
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

    #[cfg(feature = "native-smoke")]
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

    pub(super) fn pause(&mut self, duration: Option<Duration>, cx: &mut Context<Self>) {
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
        if self.recorder.failed && self.writable {
            let _ = self.capture_worker(cx).try_send(Command::Retry);
        }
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
            status.set_paused(paused);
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
        const NOTICE: &str = "Can't Save · Recording Paused";
        self.recorder.failed = failed;
        self.update_pause(cx);
        if failed {
            self.show_notice(NOTICE, cx);
        } else if self.notice.as_deref() == Some(self.t(NOTICE)) {
            self.notice = None;
            self.notice_task = None;
            if let Some(status) = &self.status {
                status.set_notice(None);
            }
        }
    }
}

// A single worker owns the failed snapshot and awaits every write. A clear can therefore
// neither overtake an in-flight save nor leave a matching retry behind after its reply.
async fn run_recorder(
    weak: WeakEntity<SheetWindow>,
    commands: Receiver<Command>,
    cx: &mut AsyncApp,
) {
    let mut pending: Option<Capture> = None;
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
        if matches!(
            command,
            Command::Retry | Command::Maintain { history: true, .. }
        ) && let Some(copy) = pending.take()
        {
            let limits = policy.clone();
            pending = cx
                .background_spawn(async move { (!copy.expired(&limits)).then_some(copy) })
                .await;
            if pending.is_none() {
                let _ = weak.update(cx, |sheet, cx| sheet.set_save_failure(false, cx));
            }
        }
        let copy = match command {
            Command::Save(copy) => copy,
            Command::Retry => {
                let Some(copy) = pending.take() else { continue };
                copy
            }
            Command::Clear { since, reply } => {
                let result = cx
                    .background_spawn(async move {
                        DatabaseWriter::open(&path)?.clear_clipboard_history(since)
                    })
                    .await;
                if result.is_ok() {
                    let discarded = pending
                        .take_if(|copy| since.is_none_or(|start| copy.at >= start))
                        .is_some();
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
                let changed = cx
                    .background_spawn(async move { maintain(&path, &policy, history, storage) })
                    .await;
                // Startup cleanup can commit before the Sheet's observer gets its baseline.
                if changed {
                    let _ = weak.update(cx, |sheet, cx| {
                        if sheet.shown {
                            sheet.refresh(!sheet.loading, cx);
                        }
                    });
                }
                continue;
            }
            Command::Reconfigure => continue,
        };
        let result = cx
            .background_spawn(async move {
                let saved = DatabaseWriter::open(&path).and_then(|db| {
                    if capture(&db, &copy.snapshot)?.is_some() {
                        trim_history(&db, &policy);
                    }
                    Ok(())
                });
                saved.map_err(|error| (error, copy))
            })
            .await;
        if let Err((error, copy)) = result {
            eprintln!("Clipboard save failed: {error}");
            pending = Some(copy);
            let _ = weak.update(cx, |sheet, cx| sheet.set_save_failure(true, cx));
        } else {
            let _ = weak.update(cx, |sheet, cx| {
                if sheet.pending_save_failure() {
                    sheet.set_save_failure(false, cx);
                }
            });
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

fn capture(
    db: &DatabaseWriter,
    snapshot: &ClipboardSnapshot,
) -> Result<Option<i64>, PersistenceError> {
    if snapshot.file_paths.is_empty() {
        db.save_clipboard(
            &snapshot.formats,
            snapshot.source_app.as_deref(),
            snapshot.source_app_name.as_deref(),
        )
    } else {
        db.save_clipboard_files(
            &snapshot.file_paths,
            snapshot.source_app.as_deref(),
            snapshot.source_app_name.as_deref(),
        )
        .map(Some)
    }
}
