use super::*;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use wdrop_domain::{PreferenceKey, RegisteredPreferenceDefaults, StorageMode};
use wdrop_persistence::{FileProgress, PersistenceError};
use wdrop_platform::PromiseDelivery;

fn max_item_bytes(policy: &RegisteredPreferenceDefaults) -> usize {
    (policy.clipboard_maximum_item_size_mb.max(1) as usize).saturating_mul(1_048_576)
}

use wdrop_platform::{LargeFileChoice, confirm_cut, large_file_choice};

struct Import {
    copy: ClipboardSnapshot,
    zone: Zone,
    mode: StorageMode,
    collection: Option<uuid::Uuid>,
    maximum: usize,
}

impl Import {
    fn save(
        &self,
        path: &std::path::Path,
        progress: &dyn Fn(FileProgress) -> bool,
    ) -> Result<(i64, uuid::Uuid), PersistenceError> {
        let db = DatabaseWriter::open(path)?;
        let copy = &self.copy;
        let app = copy.source_app.as_deref();
        let name = copy.source_app_name.as_deref();
        db.file_lifecycle().with_progress(progress).import_drop(
            &copy.file_paths,
            &copy.formats,
            (self.zone, self.mode, self.collection),
            (app, name),
            self.maximum,
        )
    }
}

pub(super) fn start(
    status: &mut StatusItem,
    handle: WindowHandle<SheetWindow>,
    database: PathBuf,
    chinese: bool,
    send_to: Option<wdrop_platform::SendToRequest>,
    cx: &mut App,
) {
    let send = start_imports(handle, database.clone(), chinese, cx);
    let drop_import = send.clone();
    status.install_imports(move |incoming| {
        let request = Import {
            copy: incoming.copy,
            zone: incoming.zone,
            mode: incoming.mode,
            collection: incoming.collection.map(uuid::Uuid::from_bytes),
            maximum: max_item_bytes(&Platform::clipboard_preferences()),
        };
        drop_import
            .try_send((
                request,
                incoming.pending,
                incoming.from_sheet,
                Platform::sheet_presentation(),
            ))
            .is_ok()
    });
    let send_to_import = send.clone();
    status.set_send_to_handler(move |request| {
        let mode = if request.zone == Zone::Library {
            StorageMode::Copy
        } else {
            StorageMode::Reference
        };
        let _ = send_to_import.try_send((
            Import {
                copy: wdrop_platform::ClipboardSnapshot {
                    formats: Vec::new(),
                    file_paths: request.paths,
                    source_app: Some("explorer.exe".into()),
                    source_app_name: Some("File Explorer".into()),
                    allow_external_processing: true,
                },
                zone: request.zone,
                mode,
                collection: None,
                maximum: max_item_bytes(&Platform::clipboard_preferences()),
            },
            None,
            false,
            Platform::sheet_presentation(),
        ));
    });
    let (drop_events, drop_updates) = async_channel::unbounded();
    status.watch_drop_updates(move |event| {
        let _ = drop_events.try_send(event);
    });
    let _ = handle.update(cx, |_, window, _| {
        if let Err(error) = status.attach_drop_receiver(window, super::drop_collections(database)) {
            eprintln!("Cannot register Sheet drop targets: {error}");
        }
    });
    let (events, shakes) = async_channel::unbounded();
    status.watch_shakes(move |hover| {
        let _ = events.try_send(hover);
    });
    if let Some(request) = send_to {
        let mode = if request.zone == Zone::Library {
            StorageMode::Copy
        } else {
            StorageMode::Reference
        };
        let _ = send.try_send((
            Import {
                copy: wdrop_platform::ClipboardSnapshot {
                    formats: Vec::new(),
                    file_paths: request.paths,
                    source_app: Some("explorer.exe".into()),
                    source_app_name: Some("File Explorer".into()),
                    allow_external_processing: true,
                },
                zone: request.zone,
                mode,
                collection: None,
                maximum: max_item_bytes(&Platform::clipboard_preferences()),
            },
            None,
            false,
            Platform::sheet_presentation(),
        ));
    }
    cx.spawn(async move |cx| {
        while let Ok(event) = drop_updates.recv().await {
            let _ = handle.update(cx, |sheet, _, cx| {
                sheet.update_drop_event(event, cx);
            });
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        let mut opened = None;
        while let Ok(event) = shakes.recv().await {
            if let Some(hover) = event {
                if !Platform::preference_bool(PreferenceKey::SHEET_SHAKE_TO_DROP_ENABLED, true) {
                    continue;
                }
                opened = handle
                    .update(cx, |sheet, window, cx| {
                        if sheet.shown {
                            return None;
                        }
                        sheet.begin_shake_drop(hover, window, cx);
                        sheet.shown.then(Platform::sheet_presentation)
                    })
                    .ok()
                    .flatten();
                continue;
            }
            let Some(presentation) = opened.take() else {
                continue;
            };
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                if presentation != Platform::sheet_presentation() {
                    return;
                }
                let accepted = handle
                    .update(cx, |_, window, _| Platform::shake_drop_accepted(window))
                    .ok()
                    .flatten();
                let Some(accepted) = accepted else { return };
                if accepted {
                    cx.background_executor()
                        .timer(Duration::from_millis(700))
                        .await;
                }
                let _ = handle.update(cx, |sheet, window, cx| {
                    if presentation != Platform::sheet_presentation() {
                        return;
                    }
                    Platform::end_sheet_drop(window);
                    if sheet
                        .drop_session
                        .as_ref()
                        .is_some_and(|session| !session.shaken)
                    {
                        return;
                    }
                    if !accepted
                        || Platform::preference_bool(
                            PreferenceKey::SHEET_HIDES_AFTER_SHAKE_DROP,
                            true,
                        )
                    {
                        sheet.hide(window, cx);
                    } else {
                        sheet.drop_session = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    })
    .detach();
}

type PromisedFiles = (Receiver<PromiseDelivery>, Arc<tempfile::TempDir>);
type ImportRequest = (Import, Option<PromisedFiles>, bool, u64);

fn start_imports(
    handle: WindowHandle<SheetWindow>,
    database: PathBuf,
    chinese: bool,
    cx: &mut App,
) -> Sender<ImportRequest> {
    let (send, requests) = async_channel::unbounded::<ImportRequest>();
    let (undo, moves) = async_channel::unbounded();
    let store = database.clone();
    cx.spawn(async move |cx| {
        while let Ok(id) = moves.recv().await {
            let path = store.clone();
            let result = cx
                .background_spawn(async move { DatabaseWriter::open(&path)?.put_back(id) })
                .await;
            let _ = handle.update(cx, |sheet, _, cx| {
                let message = match (result.is_ok(), chinese) {
                    (true, true) => "已放回原处",
                    (true, false) => "Put back in original location",
                    (false, true) => "无法将文件放回原处",
                    (false, false) => "Couldn’t put files back",
                };
                sheet.show_notice(message, cx);
                if sheet.shown && result.is_ok() {
                    sheet.refresh(true, cx);
                }
            });
        }
    })
    .detach();

    cx.spawn(async move |cx| {
        while let Ok((mut request, pending, from_sheet, presentation)) = requests.recv().await {
            if request.mode == StorageMode::Moved && !confirm_cut(chinese) {
                continue;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            let scope = request
                .collection
                .map_or_else(|| Scope::from(request.zone), Scope::Collection);
            let moved = request.mode == StorageMode::Moved;
            let receiving = pending.is_some();
            let _ = handle.update(cx, |sheet, _, cx| {
                sheet.notice_task = None;
                sheet.notice = None;
                cx.notify();
                if let Some(status) = &sheet.status {
                    status.set_import_cancel(Some(cancel.clone()));
                    status.set_notice(Some(match (receiving, chinese) {
                        (true, true) => "正在接收文件…",
                        (true, false) => "Receiving files…",
                        (false, true) => "正在导入…",
                        (false, false) => "Importing…",
                    }));
                }
            });
            let mut incomplete = false;
            let mut missing_files = false;
            let result = async {
                if request.mode == StorageMode::Copy
                    && request.zone == Zone::Library
                    && !request.copy.file_paths.is_empty()
                {
                    let threshold = Platform::preference_integer(
                        PreferenceKey::LARGE_FILE_THRESHOLD_MB,
                        RegisteredPreferenceDefaults::default().large_file_threshold_mb,
                    )
                    .max(0)
                    .saturating_mul(1_048_576);
                    let path = database.clone();
                    let paths = request.copy.file_paths.clone();
                    let checking = cancel.clone();
                    let size = cx
                        .background_spawn(async move {
                            DatabaseWriter::open(&path)?.drop_confirmation_size(
                                &paths,
                                threshold,
                                &|| checking.load(Ordering::Relaxed),
                            )
                        })
                        .await?;
                    if cancel.load(Ordering::Relaxed) {
                        return Err(PersistenceError::Cancelled);
                    }
                    if let Some(bytes) = size {
                        match large_file_choice(chinese, bytes) {
                            LargeFileChoice::Copy => {}
                            LargeFileChoice::Reference => request.mode = StorageMode::Reference,
                            LargeFileChoice::Cancel => return Err(PersistenceError::Cancelled),
                        }
                    }
                }
                // Keep the private directory alive through the last read by FileLifecycle.
                let staging = if let Some((ready, directory)) = pending {
                    let delivery = wait_for_files(ready, &cancel, cx).await;
                    missing_files = matches!(delivery, Err(PersistenceError::ItemUnavailable));
                    let delivery = delivery?;
                    incomplete = delivery.incomplete;
                    request.copy.file_paths = delivery.paths;
                    request.mode = StorageMode::Copy;
                    Some(directory)
                } else {
                    None
                };
                let mode = request.mode;
                let path = database.clone();
                let progress = Arc::new(std::sync::Mutex::new(Progress::default()));
                let shared = progress.clone();
                let worker = cx.background_spawn(async move {
                    let _staging = staging;
                    request.save(&path, &|event| {
                        shared.lock().unwrap().record(event);
                        !cancel.load(Ordering::Relaxed)
                    })
                });
                let mut worker = std::pin::pin!(worker);
                loop {
                    if let Ok(result) = worker
                        .as_mut()
                        .with_timeout(Duration::from_millis(100), cx.background_executor())
                        .await
                    {
                        break result;
                    }
                    let title = progress.lock().unwrap().title(mode, chinese);
                    let _ = handle.read_with(cx, |sheet, _| {
                        if let Some(status) = &sheet.status {
                            status.set_notice(Some(&title));
                        }
                    });
                }
            }
            .await;
            let _ = handle.update(cx, |sheet, window, cx| {
                if let Some(status) = &sheet.status {
                    status.set_import_cancel(None);
                    status.set_notice(None);
                }
                let message = match (&result, chinese) {
                    (Err(PersistenceError::Cancelled), true) => "已取消导入",
                    (Err(PersistenceError::Cancelled), false) => "Import cancelled",
                    (Err(_), _) if missing_files => "The other app didn't provide the files.",
                    (Err(_), true) => "导入失败",
                    (Err(_), false) => "Import failed",
                    (Ok(_), _) if incomplete => {
                        "Only some files were imported. The other app didn't provide the rest."
                    }
                    (Ok(_), true) if moved => "已移入库，可在菜单栏撤销",
                    (Ok(_), false) if moved => "Moved to Library · Undo in menu bar",
                    (Ok(_), true) if scope == Scope::Shelf => "已放入暂存",
                    (Ok(_), false) if scope == Scope::Shelf => "Added to Shelf",
                    (Ok(_), true) if matches!(scope, Scope::Collection(_)) => "已钉住到集合",
                    (Ok(_), false) if matches!(scope, Scope::Collection(_)) => {
                        "Pinned to collection"
                    }
                    (Ok(_), true) => "已钉住到库",
                    (Ok(_), false) => "Pinned to Library",
                };
                sheet.show_notice(message, cx);
                if let Ok((_, id)) = result {
                    if moved && let Some(status) = &sheet.status {
                        let undo = undo.clone();
                        status.offer_cut_undo(move || {
                            let _ = undo.try_send(id);
                        });
                    }
                    let current = Platform::sheet_presentation();
                    if (sheet.shown && current == presentation)
                        || (!sheet.shown && from_sheet && current == presentation.wrapping_add(1))
                    {
                        sheet.query.clear();
                        sheet
                            .search_input
                            .update(cx, |input, cx| input.set_text("", cx));
                        sheet.browse = Browse::new(scope);
                        if sheet.shown {
                            window.focus(&sheet.focus_handle);
                            sheet.refresh(false, cx);
                        } else {
                            Platform::remember_sheet_tab(scope.zone());
                        }
                    }
                }
            });
            if let Err(error) = result
                && !matches!(error, PersistenceError::Cancelled)
            {
                eprintln!("Import failed: {error}");
            }
        }
    })
    .detach();
    send
}

async fn wait_for_files(
    ready: Receiver<PromiseDelivery>,
    cancel: &AtomicBool,
    cx: &AsyncApp,
) -> Result<PromiseDelivery, PersistenceError> {
    let deadline = std::time::Instant::now() + Duration::from_secs(300);
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(PersistenceError::Cancelled);
        }
        match ready.try_recv() {
            Ok(delivery) if !delivery.paths.is_empty() => return Ok(delivery),
            Err(async_channel::TryRecvError::Empty) if std::time::Instant::now() < deadline => {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await
            }
            _ => return Err(PersistenceError::ItemUnavailable),
        }
    }
}

#[derive(Default)]
struct Progress {
    index: usize,
    total: usize,
    bytes: u64,
    committing: bool,
}
impl Progress {
    fn record(&mut self, event: FileProgress) {
        match event {
            FileProgress::Preparing { index, total } => {
                self.index = index + 1;
                self.total = total;
            }
            FileProgress::Reading { bytes } => self.bytes = self.bytes.saturating_add(bytes),
            FileProgress::Moved { completed, total }
            | FileProgress::Restored { completed, total } => {
                self.index = completed;
                self.total = total;
            }
            FileProgress::Committing | FileProgress::Committed => self.committing = true,
        }
    }
    fn title(&self, mode: StorageMode, zh: bool) -> String {
        let action = match (mode, zh) {
            (StorageMode::Moved, true) => "正在剪切",
            (StorageMode::Moved, false) => "Moving",
            (StorageMode::Copy, true) => "正在复制",
            (StorageMode::Copy, false) => "Copying",
            (_, true) => "正在导入",
            (_, false) => "Importing",
        };
        if self.committing {
            return if zh { "正在保存…" } else { "Saving…" }.into();
        }
        if self.total == 0 {
            return format!("{action}…");
        }
        let mut title = format!("{action} {}/{}", self.index, self.total);
        if self.bytes > 0 {
            title.push_str(&format!(" · {:.1} MB", self.bytes as f64 / 1_048_576.));
        }
        title
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wdrop_persistence::{DatabaseReader, Representation};

    #[gpui::test]
    fn drop_worker_reveals_collection_but_late_import_preserves_new_search(
        cx: &mut gpui::TestAppContext,
    ) {
        let sandbox = tempfile::tempdir().unwrap();
        let database = sandbox.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&database).unwrap();
        let collection = writer.create_collection("Reading").unwrap();
        let handle = cx.add_window(|window, cx| {
            let mut sheet = SheetWindow::new(
                database.clone(),
                Zone::Clipboard,
                SheetCardSize::Medium,
                false,
                window,
                cx,
            );
            sheet.writable = true;
            sheet.query = "old search".into();
            sheet
        });
        let sender = cx.update(|cx| start_imports(handle, database.clone(), false, cx));
        let note = |text, presentation| {
            (
                Import {
                    copy: ClipboardSnapshot {
                        file_paths: vec![],
                        formats: vec![Representation::plain_text(text)],
                        source_app: Some("org.example.reader".into()),
                        source_app_name: Some("Reader".into()),
                        allow_external_processing: true,
                    },
                    zone: Zone::Library,
                    mode: StorageMode::Copy,
                    collection: Some(collection),
                    maximum: 1024,
                },
                None,
                true,
                presentation,
            )
        };
        let current = Platform::sheet_presentation();
        sender.try_send(note("A new note", current)).unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |sheet, _, _| {
                assert_eq!(sheet.browse.scope, Scope::Collection(collection));
                assert!(sheet.query.is_empty());
                assert_eq!(sheet.rows.len(), 1);
                assert_eq!(sheet.rows[0].title, "A new note");
                sheet.query = "new search".into();
                sheet.browse = Browse::new(Scope::Shelf);
            })
            .unwrap();
        sender
            .try_send(note("Earlier drop", current.wrapping_sub(2)))
            .unwrap();
        cx.run_until_parked();
        handle
            .read_with(cx, |sheet, _| {
                assert_eq!(sheet.query, "new search");
                assert_eq!(sheet.browse.scope, Scope::Shelf);
            })
            .unwrap();
        let reader = DatabaseReader::open(&database).unwrap();
        assert_eq!(reader.collections().unwrap()[0].item_count, 2);
    }

    #[gpui::test]
    fn promised_drop_keeps_owned_bytes_after_the_receiver_releases_staging(
        cx: &mut gpui::TestAppContext,
    ) {
        let sandbox = tempfile::tempdir().unwrap();
        let database = sandbox.path().join("wdrop.sqlite");
        let _writer = DatabaseWriter::open(&database).unwrap();
        let handle = cx.add_window(|window, cx| {
            let mut sheet = SheetWindow::new(
                database.clone(),
                Zone::Clipboard,
                SheetCardSize::Medium,
                false,
                window,
                cx,
            );
            sheet.writable = true;
            sheet
        });
        let sender = cx.update(|cx| start_imports(handle, database.clone(), false, cx));
        let staging = Arc::new(tempfile::tempdir().unwrap());
        let attachment = staging.path().join("attachment.txt");
        let (deliver, ready) = async_channel::bounded(1);
        let import = Import {
            copy: ClipboardSnapshot {
                file_paths: vec![],
                formats: vec![],
                source_app: Some("org.example.mail".into()),
                source_app_name: Some("Mail".into()),
                allow_external_processing: true,
            },
            zone: Zone::Shelf,
            mode: StorageMode::Copy,
            collection: None,
            maximum: 1024,
        };
        sender
            .try_send((
                import,
                Some((ready, staging)),
                true,
                Platform::sheet_presentation(),
            ))
            .unwrap();
        cx.run_until_parked();
        let reader = DatabaseReader::open(&database).unwrap();
        assert!(reader.recent_items("shelf", 1).unwrap().is_empty());
        std::fs::write(&attachment, b"promised bytes").unwrap();
        deliver
            .try_send(PromiseDelivery {
                paths: vec![attachment.clone()],
                incomplete: true,
            })
            .unwrap();
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        assert!(!attachment.exists());
        assert!(
            handle
                .read_with(cx, |sheet, _| sheet
                    .notice
                    .as_deref()
                    .is_some_and(|message| message.contains("Only some files")))
                .unwrap()
        );
        let saved = reader.recent_items("shelf", 1).unwrap().pop().unwrap();
        assert_eq!(saved.source_app.as_deref(), Some("org.example.mail"));
        let paths = reader.file_paths(saved.row_id).unwrap();
        assert_eq!(std::fs::read(&paths[0]).unwrap(), b"promised bytes");
    }

    #[test]
    fn drop_size_check_can_cancel_before_reading_and_skips_cloneable_files() {
        let sandbox = tempfile::tempdir().unwrap();
        let path = sandbox.path().join("document");
        std::fs::write(&path, [42; 8192]).unwrap();
        let db = DatabaseWriter::open(&sandbox.path().join("store/wdrop.sqlite")).unwrap();
        let sources = [path];
        assert!(matches!(
            db.drop_confirmation_size(&sources, 0, &|| true),
            Err(PersistenceError::Cancelled)
        ));
        assert_eq!(
            db.drop_confirmation_size(&sources, 0, &|| false).unwrap(),
            None
        );
    }

    #[test]
    fn mixed_drop_preserves_content_in_one_collection_and_rolls_back_on_cancel() {
        let sandbox = tempfile::tempdir().unwrap();
        let source = sandbox.path().join("sample.txt");
        std::fs::write(&source, b"content").unwrap();
        let db = sandbox.path().join("store/wdrop.sqlite");
        let writer = DatabaseWriter::open(&db).unwrap();
        let collection = writer.create_collection("Reading").unwrap();
        let reader = DatabaseReader::open(&db).unwrap();
        let copy = ClipboardSnapshot {
            source_app: Some("org.example.test".into()),
            source_app_name: Some("Example".into()),
            file_paths: vec![source.clone()],
            formats: vec![
                Representation::plain_text("Read me"),
                Representation {
                    type_id: "public.url".into(),
                    item_index: 1,
                    data: b"https://example.org".to_vec(),
                },
            ],
            allow_external_processing: true,
        };
        let request = Import {
            copy,
            mode: StorageMode::Moved,
            zone: Zone::Library,
            collection: Some(collection),
            maximum: usize::MAX,
        };
        let result = request.save(&db, &|event| event != FileProgress::Committing);
        assert!(matches!(result, Err(PersistenceError::Cancelled)));
        assert_eq!(std::fs::read(&source).unwrap(), b"content");
        assert_eq!(reader.collections().unwrap()[0].item_count, 0);
        let (_, moved) = request.save(&db, &|_| true).unwrap();
        assert!(!source.exists());
        assert_eq!(reader.collections().unwrap()[0].item_count, 2);
        let items = reader.recent_items("library", 5).unwrap();
        assert!(
            items
                .iter()
                .all(|item| item.source_app.as_deref() == Some("org.example.test"))
        );
        let text = items.iter().find(|item| !item.is_file).unwrap();
        let formats = reader.representations(text.row_id).unwrap();
        assert!(formats.contains(&request.copy.formats[0]));
        assert!(formats.contains(&request.copy.formats[1]));
        writer.put_back(moved).unwrap();
        assert_eq!(std::fs::read(&source).unwrap(), b"content");
        assert_eq!(reader.representations(text.row_id).unwrap(), formats);
    }
}

#[cfg(test)]
mod preference_tests {
    use super::*;
    #[test]
    fn drop_representation_budget_uses_registered_twenty_megabyte_default() {
        assert_eq!(
            max_item_bytes(&RegisteredPreferenceDefaults::default()),
            20 * 1_048_576
        );
        let mut configured = RegisteredPreferenceDefaults::default();
        configured.clipboard_maximum_item_size_mb = 7;
        assert_eq!(max_item_bytes(&configured), 7 * 1_048_576);
        configured.clipboard_maximum_item_size_mb = 0;
        assert_eq!(max_item_bytes(&configured), 1_048_576);
    }
}
