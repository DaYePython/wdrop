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
use wdrop_platform_macos::PromiseDelivery;

fn max_item_bytes(policy: &RegisteredPreferenceDefaults) -> usize {
    (policy.clipboard_maximum_item_size_mb.max(1) as usize).saturating_mul(1_048_576)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[allow(dead_code)]
enum LargeFileChoice {
    Copy,
    Reference,
    Cancel,
}

#[cfg(target_os = "macos")]
fn large_file_choice(chinese: bool, bytes: i64) -> LargeFileChoice {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSAlert;
    use objc2_foundation::NSString;
    let Some(mtm) = MainThreadMarker::new() else {
        return LargeFileChoice::Cancel;
    };
    let alert = NSAlert::new(mtm);
    let text = |en, zh| NSString::from_str(if chinese { zh } else { en });
    alert.setMessageText(&text(
        "Large files need additional storage",
        "大文件需要额外存储空间",
    ));
    alert.setInformativeText(&text("Copy these files into the Library? Keeping a reference uses no space, but the item won't open if the original is deleted or its disk is disconnected.", "将这些文件复制到资料库？保留引用不会占用空间，但原文件删除或磁盘断开后将无法打开。"));
    let size = bytes as f64 / 1_048_576.;
    let action = if chinese { "复制" } else { "Copy" };
    alert.addButtonWithTitle(&NSString::from_str(&format!("{action} ({size:.1} MB)")));
    alert.addButtonWithTitle(&text("Keep Reference", "保留引用"));
    alert.addButtonWithTitle(&text("Cancel", "取消"));
    match alert.runModal() {
        1000 => LargeFileChoice::Copy,
        1001 => LargeFileChoice::Reference,
        _ => LargeFileChoice::Cancel,
    }
}

#[cfg(not(target_os = "macos"))]
fn large_file_choice(_chinese: bool, _bytes: i64) -> LargeFileChoice {
    LargeFileChoice::Cancel
}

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

#[cfg(target_os = "macos")]
fn confirm_cut(chinese: bool) -> bool {
    if Mac::preference_bool(
        PreferenceKey::HAS_EXPLAINED_CUT,
        RegisteredPreferenceDefaults::default().has_explained_cut,
    ) {
        return true;
    }
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSAlert;
    use objc2_foundation::NSString;
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let alert = NSAlert::new(mtm);
    let text = |en, zh| NSString::from_str(if chinese { zh } else { en });
    alert.setMessageText(&text(
        "Cutting moves files into wdrop",
        "剪切会将文件移入 wdrop",
    ));
    alert.setInformativeText(&text(
        "Files leave their original location. You can put them back at any time. This message appears only once.",
        "文件将从原位置移走。你可以随时将它们放回原处。此提示只显示一次。",
    ));
    alert.addButtonWithTitle(&text("Move", "剪切"));
    alert.addButtonWithTitle(&text("Cancel", "取消"));
    let confirmed = alert.runModal() == 1000;
    if confirmed {
        Mac::set_preference_bool(PreferenceKey::HAS_EXPLAINED_CUT, true);
    }
    confirmed
}

#[cfg(not(target_os = "macos"))]
fn confirm_cut(_chinese: bool) -> bool {
    false
}

pub(super) fn start(
    status: &mut StatusItem,
    handle: WindowHandle<SheetWindow>,
    database: PathBuf,
    chinese: bool,
    cx: &mut App,
) {
    let send = start_imports(handle, database.clone(), chinese, cx);
    status.install_imports(move |incoming| {
        let request = Import {
            copy: incoming.copy,
            zone: incoming.zone,
            mode: incoming.mode,
            collection: incoming.collection.map(uuid::Uuid::from_bytes),
            maximum: max_item_bytes(&Mac::clipboard_preferences()),
        };
        send.try_send((
            request,
            incoming.pending,
            incoming.from_sheet,
            Mac::sheet_presentation(),
        ))
        .is_ok()
    });
    let _ = handle.update(cx, |_, window, _| {
        if let Err(error) = status.attach_drop_receiver(window, database.clone()) {
            eprintln!("Cannot register Sheet drop targets: {error}");
        }
    });
    let (events, shakes) = async_channel::unbounded();
    status.watch_shakes(move |hover| {
        let _ = events.try_send(hover);
    });
    cx.spawn(async move |cx| {
        while let Ok(event) = shakes.recv().await {
            if let Some(hover) = event {
                let _ = handle.update(cx, |sheet, window, cx| {
                    if !sheet.shown {
                        sheet.show(Mac::opening_sheet_tab(), window, cx);
                        Mac::begin_shake_drop(window, hover);
                    }
                });
                continue;
            }
            // AppKit can send the mouse-up before performDragOperation:.
            let presentation = Mac::sheet_presentation();
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let accepted = handle
                .update(cx, |_, window, _| Mac::shake_drop_accepted(window))
                .ok()
                .flatten();
            let Some(accepted) = accepted else { continue };
            if accepted {
                cx.background_executor()
                    .timer(Duration::from_millis(700))
                    .await;
            }
            let _ = handle.update(cx, |sheet, window, cx| {
                if presentation != Mac::sheet_presentation() {
                    return;
                }
                Mac::end_sheet_drop(window);
                if !accepted
                    || Mac::preference_bool(PreferenceKey::SHEET_HIDES_AFTER_SHAKE_DROP, true)
                {
                    sheet.hide(window, cx);
                }
            });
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
                    let threshold = Mac::preference_integer(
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
                    let current = Mac::sheet_presentation();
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
                            Mac::remember_sheet_tab(scope.zone());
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
        let current = Mac::sheet_presentation();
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
                Mac::sheet_presentation(),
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
