use super::*;
use chrono::Utc;
use gpui::WindowHandle;
use std::time::Duration;
use uuid::Uuid;
use wdrop_domain::RegisteredPreferenceDefaults;
use wdrop_persistence::{ClipboardQueue, DatabaseWriter, PendingClipboardCapture};
use wdrop_platform_macos::{ClipboardMonitor, StatusAction, StatusItem};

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
            let monitor = if prefs.records_clipboard {
                ClipboardMonitor::new()
                    .map_err(|error| {
                        eprintln!("Cannot start recording: {error}");
                        sheet.show_notice("Unavailable", cx);
                    })
                    .ok()
            } else {
                None
            };
            sheet.start_monitor(monitor, prefs, cx);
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
                StatusAction::RetrySaving => sheet.retry_pending_saves(),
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
    pub(super) fn pending_save_failure(&self) -> bool {
        self.retry_save.is_some()
    }

    pub(super) fn retry_pending_saves(&self) {
        if let Some(retry) = &self.retry_save {
            let _ = retry.try_send(());
        }
    }

    fn update_recording_status(&self, cx: &mut Context<Self>) {
        if let Some(status) = &self.status {
            status.set_recording_state(self.paused, self.pending_save_failure());
        }
        cx.notify();
    }

    pub(super) fn pause(&mut self, duration: Option<Duration>, cx: &mut Context<Self>) {
        self.paused = true;
        self.resume_task = duration.map(|delay| {
            cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(delay).await;
                let _ = weak.update(cx, |sheet, cx| sheet.resume(cx));
            })
        });
        self.update_recording_status(cx);
    }

    pub(super) fn resume(&mut self, cx: &mut Context<Self>) {
        self.resume_task = None;
        self.paused = false;
        if let Some(monitor) = &mut self.monitor {
            monitor.reset();
        }
        self.update_recording_status(cx);
    }

    fn maintain_history(
        &mut self,
        queue: ClipboardQueue,
        policy: RegisteredPreferenceDefaults,
        cx: &mut Context<Self>,
    ) {
        let path = self.database.clone();
        self.maintenance_task = Some(cx.spawn(async move |weak, cx| {
            loop {
                let queue = queue.clone();
                let path = path.clone();
                let policy = policy.clone();
                let result = cx
                    .background_spawn(async move {
                        let now = Utc::now();
                        if let Err(error) = queue.prune(&policy, now) {
                            eprintln!("Pending Clipboard cleanup failed: {error}");
                        }
                        DatabaseWriter::open(&path)?.trim_clipboard_history(&policy, now)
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
        monitor: Option<ClipboardMonitor>,
        policy: RegisteredPreferenceDefaults,
        cx: &mut Context<Self>,
    ) {
        self.monitor = monitor.map(|monitor| monitor.with_preferences(&policy));
        let queue = ClipboardQueue::new(AppPaths {
            root: self
                .database
                .parent()
                .expect("app database has a parent")
                .to_owned(),
        });
        self.maintain_history(queue.clone(), policy.clone(), cx);
        self.capture_task = Some(cx.spawn(async move |weak, cx| {
            // A retry saves only the original copy. Manual pauses apply to polling,
            // independently of whether a save is waiting for a retry.
            let mut recovering = true;
            loop {
                if !recovering {
                    let Ok(Some(interval)) = weak.read_with(cx, |sheet, _| {
                        sheet.monitor.as_ref().map(ClipboardMonitor::interval)
                    }) else {
                        break;
                    };
                    cx.background_executor().timer(interval).await;
                    let Ok(Some(snapshot)) = weak.update(cx, |sheet, _| {
                        if sheet.paused {
                            return None;
                        }
                        sheet.monitor.as_mut()?.poll()
                    }) else {
                        continue;
                    };
                    if let Err(error) = queue.enqueue(PendingClipboardCapture {
                        capture_id: Uuid::new_v4(),
                        captured_at: Utc::now(),
                        formats: snapshot.formats,
                        file_paths: snapshot.file_paths,
                        source_app: snapshot.source_app,
                        source_app_name: snapshot.source_app_name,
                    }) {
                        eprintln!("Invalid Clipboard capture: {error}");
                        continue;
                    }
                }
                let queue = queue.clone();
                let policy = policy.clone();
                let result = cx
                    .background_spawn(async move { queue.flush(&policy, Utc::now()) })
                    .await;
                if let Err(error) = result {
                    eprintln!("Clipboard save failed: {error}");
                    let (retry, requested) = async_channel::bounded(1);
                    let _ = weak.update(cx, |sheet, cx| {
                        sheet.retry_save = Some(retry);
                        sheet.update_recording_status(cx);
                    });
                    if requested.recv().await.is_err() {
                        break;
                    }
                    recovering = true;
                } else if recovering {
                    recovering = false;
                    let _ = weak.update(cx, |sheet, cx| {
                        if sheet.retry_save.take().is_some() {
                            if let Some(monitor) = &mut sheet.monitor {
                                monitor.reset();
                            }
                            sheet.update_recording_status(cx);
                        }
                        // The observer may have opened after the startup commit.
                        if sheet.shown {
                            sheet.refresh(!sheet.loading, cx);
                        }
                    });
                }
            }
        }));
    }
}
