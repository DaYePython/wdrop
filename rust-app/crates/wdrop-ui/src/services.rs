use super::*;
use chrono::Utc;
use gpui::WindowHandle;
use std::time::Duration;
use wdrop_domain::RegisteredPreferenceDefaults;
use wdrop_persistence::{DatabaseWriter, PersistenceError};
use wdrop_platform_macos::{ClipboardMonitor, ClipboardSnapshot, StatusAction, StatusItem};

pub(super) fn start(handle: WindowHandle<SheetWindow>, writable: bool, cx: &mut App) {
    let (sender, actions) = async_channel::unbounded();
    let prefs = Mac::clipboard_preferences();
    let installed = StatusItem::install(
        Mac::prefers_simplified_chinese(),
        writable && prefs.records_clipboard,
        move |action| {
            let _ = sender.try_send(action);
        },
    );
    let _ = handle.update(cx, |sheet, _, cx| {
        match installed {
            Ok(status) => sheet.status = Some(status),
            Err(error) => eprintln!("Unable to start menu bar integration: {error}"),
        }
        sheet.writable = writable;
        if writable {
            if !prefs.records_clipboard {
                sheet.maintain_history(prefs, cx);
                return;
            }
            match ClipboardMonitor::new() {
                Ok(monitor) => {
                    sheet.start_monitor(monitor, prefs, cx);
                }
                Err(error) => {
                    eprintln!("Cannot start recording: {error}");
                    sheet.show_notice("Unavailable", cx);
                }
            }
        }
    });
    cx.spawn(async move |cx| {
        while let Ok(action) = actions.recv().await {
            let result = handle.update(cx, |sheet, window, cx| match action {
                StatusAction::ToggleSheet if sheet.shown => sheet.hide(window, cx),
                StatusAction::ToggleSheet | StatusAction::OpenSheet => {
                    sheet.show(Mac::opening_sheet_tab(), window, cx)
                }
                StatusAction::Pause(duration) => sheet.pause(duration, cx),
                StatusAction::Resume => sheet.resume(cx),
                StatusAction::Quit => cx.quit(),
            });
            if result.is_err() {
                break;
            }
        }
    })
    .detach();
}

impl SheetWindow {
    pub(super) fn pause(&mut self, duration: Option<Duration>, cx: &mut Context<Self>) {
        self.paused = true;
        if let Some(status) = &mut self.status {
            status.set_paused(true);
        }
        self.resume_task = duration.map(|delay| {
            cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(delay).await;
                let _ = weak.update(cx, |sheet, cx| sheet.resume(cx));
            })
        });
        cx.notify();
    }

    pub(super) fn resume(&mut self, cx: &mut Context<Self>) {
        self.resume_task = None;
        self.paused = false;
        self.notice = None;
        if let Some(status) = &mut self.status {
            status.set_paused(false);
        }
        if let Some(monitor) = &mut self.monitor {
            monitor.reset();
        }
        cx.notify();
    }

    fn maintain_history(&mut self, policy: RegisteredPreferenceDefaults, cx: &mut Context<Self>) {
        let path = self.database.clone();
        self.maintenance_task = Some(cx.spawn(async move |weak, cx| {
            loop {
                let path = path.clone();
                let policy = policy.clone();
                let result = cx
                    .background_spawn(async move {
                        DatabaseWriter::open(&path)?.trim_clipboard_history(&policy, Utc::now())
                    })
                    .await;
                match result {
                    Ok(0) => {}
                    Ok(_) => {
                        let _ = weak.update(cx, |sheet, cx| {
                            if sheet.shown {
                                sheet.refresh(!sheet.loading, cx);
                            }
                        });
                    }
                    Err(error) => eprintln!("Clipboard cleanup failed: {error}"),
                }
                cx.background_executor()
                    .timer(Duration::from_secs(600))
                    .await;
            }
        }));
    }

    pub(super) fn start_monitor(
        &mut self,
        monitor: ClipboardMonitor,
        policy: RegisteredPreferenceDefaults,
        cx: &mut Context<Self>,
    ) {
        self.monitor = Some(monitor.with_preferences(&policy));
        self.maintain_history(policy.clone(), cx);
        let path = self.database.clone();
        self.capture_task = Some(cx.spawn(async move |weak, cx| {
            let mut pending = None;
            loop {
                let Ok(Some(interval)) = weak.read_with(cx, |sheet, _| {
                    sheet.monitor.as_ref().map(ClipboardMonitor::interval)
                }) else {
                    break;
                };
                cx.background_executor().timer(interval).await;
                let Ok(snapshot) = weak.update(cx, |sheet, _| {
                    if sheet.paused {
                        return None;
                    }
                    pending.take().or_else(|| sheet.monitor.as_mut()?.poll())
                }) else {
                    break;
                };
                let Some(snapshot) = snapshot else { continue };
                let path = path.clone();
                let policy = policy.clone();
                let outcome = cx
                    .background_spawn(async move {
                        let saved = DatabaseWriter::open(&path).and_then(|db| {
                            if capture(&db, &snapshot)?.is_some()
                                && let Err(error) = db.trim_clipboard_history(&policy, Utc::now())
                            {
                                eprintln!("Clipboard cleanup failed: {error}");
                            }
                            Ok(())
                        });
                        saved.map_err(|error| (error, snapshot))
                    })
                    .await;
                if let Err((error, snapshot)) = outcome {
                    eprintln!("Clipboard save failed: {error}");
                    pending = Some(snapshot);
                    let _ = weak.update(cx, |sheet, cx| {
                        sheet.pause(None, cx);
                        sheet.show_notice("Can't Save · Recording Paused", cx);
                    });
                }
            }
        }));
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
