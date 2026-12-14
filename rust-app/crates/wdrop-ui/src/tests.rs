use super::*;
use gpui::{EntityInputHandler, Modifiers, TestAppContext, VisualTestContext};
use rusqlite::Connection;
use std::time::Duration;
use tempfile::TempDir;
use wdrop_domain::ItemKind;

fn fixture() -> TempDir {
    let directory = tempfile::tempdir().unwrap();
    let db = Connection::open(directory.path().join("wdrop.sqlite")).unwrap();
    db.execute_batch("
        CREATE TABLE grdb_migrations(identifier TEXT PRIMARY KEY);
        INSERT INTO grdb_migrations VALUES('v19');
        CREATE TABLE item(rowID INTEGER PRIMARY KEY, zone TEXT DEFAULT 'clipboard', storage TEXT DEFAULT 'copy',
            title TEXT DEFAULT '', searchText TEXT DEFAULT '', category TEXT, blobHash TEXT, byteSize INTEGER,
            isStack INTEGER DEFAULT 0, sourceAppName TEXT, sourceApp TEXT, kind TEXT DEFAULT 'text',
            recognizedText TEXT, isSensitive INTEGER DEFAULT 0, isRenamed INTEGER DEFAULT 0,
            createdAt TEXT DEFAULT '2026-01-01 12:00:00.000', deletedAt TEXT, parentRowID INTEGER);
        CREATE TABLE itemCollection(rowID INTEGER PRIMARY KEY, id BLOB UNIQUE, name TEXT);
        CREATE TABLE collectionItem(collectionRowID INTEGER, itemRowID INTEGER);
        INSERT INTO itemCollection VALUES (1, zeroblob(16), 'Receipts');
        INSERT INTO item(zone,title,searchText,category) VALUES
            ('library','Report','document','invoice_receipt'), ('library','Project','fn main','source_code');
        INSERT INTO collectionItem VALUES(1,1);
        INSERT INTO item(zone,title,deletedAt) VALUES ('library','Last','2026-01-10'),('library','First','2026-01-09');
        INSERT INTO item(zone,title,isStack,storage) VALUES ('shelf','Stack',1,'reference');
        INSERT INTO item(zone,title,kind,category,parentRowID) VALUES
            ('shelf','PDF','pdf','invoice_receipt',5), ('shelf','Image','image','photo',5);
        INSERT INTO item(title,searchText,kind,sourceApp,sourceAppName) VALUES
            ('Link','https://wdrop.test','link','com.apple.Safari','Safari'),
            ('Other','Other entry','text','com.apple.Notes','Notes'),
            ('Newest','wa','text','com.apple.Notes','Notes');
        CREATE VIRTUAL TABLE item_fts USING fts5(title,searchText,sourceAppName,recognizedText,
            content='item',content_rowid='rowID',tokenize='trigram');
        INSERT INTO item_fts(item_fts) VALUES('rebuild');
    ").unwrap();
    directory
}

fn open<'a>(
    dir: &TempDir,
    cx: &'a mut TestAppContext,
) -> (Entity<SheetWindow>, &'a mut VisualTestContext) {
    cx.update(TextInput::bind_keys);
    let (view, cx) = cx.add_window_view(|window, cx| {
        SheetWindow::new(
            dir.path().join("wdrop.sqlite"),
            Zone::Clipboard,
            SheetCardSize::Medium,
            false,
            window,
            cx,
        )
    });
    cx.simulate_resize(size(px(1440.), px(316.)));
    cx.run_until_parked();
    (view, cx)
}

fn click(cx: &mut VisualTestContext, selector: &'static str, mods: Modifiers) {
    let pos = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("Missing {selector}"))
        .center();
    cx.simulate_click(pos, mods);
    cx.run_until_parked();
}

fn replace_search(view: &Entity<SheetWindow>, cx: &mut VisualTestContext, value: &str) {
    cx.simulate_keystrokes("cmd-f");
    cx.update(|window, cx| {
        let search = view.read(cx).search_input.clone();
        search.update(cx, |editor, cx| {
            editor.replace_text_in_range(None, value, window, cx)
        });
    });
    cx.run_until_parked();
}

#[gpui::test]
fn tabs_stay_centered_when_search_expands_and_a_collection_has_a_long_name(
    cx: &mut TestAppContext,
) {
    let dir = fixture();
    let db = Connection::open(dir.path().join("wdrop.sqlite")).unwrap();
    db.execute(
        "UPDATE itemCollection SET name=?",
        ["共享项目资料".repeat(40)],
    )
    .unwrap();
    let (_, cx) = open(&dir, cx);
    let initial = cx.debug_bounds("sheet-tabs").unwrap();
    assert!((f32::from(initial.center().x) - 720.).abs() <= 1.);
    click(cx, "library-menu", Modifiers::none());
    cx.simulate_keystrokes("down down enter cmd-f");
    let expanded = cx.debug_bounds("sheet-tabs").unwrap();
    assert!((f32::from(expanded.center().x) - 720.).abs() <= 1.);
    assert!(expanded.size.width > initial.size.width);
    assert!(cx.debug_bounds("Library").unwrap().size.width <= px(180.));
    let search = cx.debug_bounds("search").unwrap();
    assert_eq!(search.size.width, px(280.));
    assert!(search.right() < expanded.left());
    assert!(expanded.right() < cx.debug_bounds("Type").unwrap().left());
}

#[test]
fn explicit_data_directory_never_creates_or_migrates_a_database() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("copy");
    let (paths, writable) = prepare_store(Some(root.clone())).unwrap();
    assert!(!writable && !root.exists());
    std::fs::create_dir(&root).unwrap();
    let db = Connection::open(paths.database()).unwrap();
    db.execute_batch("CREATE TABLE grdb_migrations(identifier TEXT PRIMARY KEY); INSERT INTO grdb_migrations VALUES('v18');").unwrap();
    drop(db);
    let original = std::fs::read(paths.database()).unwrap();
    let (paths, writable) = prepare_store(Some(root)).unwrap();
    assert!(!writable);
    assert_eq!(original, std::fs::read(paths.database()).unwrap());
    assert!(!paths.root.join("backups").exists());
}

#[gpui::test]
fn direct_typing_editing_and_reopening_use_the_panel_input_handler(cx: &mut TestAppContext) {
    let dir = fixture();
    let (view, cx) = open(&dir, cx);
    assert_eq!(cx.debug_bounds("search").unwrap().size.width, px(30.));
    cx.simulate_keystrokes("w a");
    assert_eq!(cx.debug_bounds("search").unwrap().size.width, px(280.));
    view.read_with(cx, |sheet, _| {
        assert_eq!(sheet.query, "wa");
        assert_eq!(sheet.items().len(), 1);
        assert_eq!(sheet.items()[0].title, "Newest");
    });
    cx.update(|window, cx| {
        view.update(cx, |sheet, cx| {
            sheet.hide(window, cx);
            sheet.show(Zone::Clipboard, window, cx);
            assert!(
                !sheet
                    .search_input
                    .read(cx)
                    .focus_handle()
                    .is_focused(window)
            );
            assert_eq!(sheet.query, "wa");
        })
    });
    cx.simulate_keystrokes("w a");
    view.read_with(cx, |sheet, _| assert_eq!(sheet.query, "wa"));
    cx.simulate_keystrokes("cmd-f d e");
    view.read_with(cx, |sheet, _| assert_eq!(sheet.query, "de"));
    cx.simulate_keystrokes("cmd-backspace cmd-z");
    view.read_with(cx, |sheet, _| assert_eq!(sheet.query, "de"));
    cx.simulate_keystrokes("cmd-shift-z");
    view.read_with(cx, |sheet, _| assert!(sheet.query.is_empty()));
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |sheet, _| assert!(sheet.shown));
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |sheet, _| assert!(!sheet.shown));
}

#[gpui::test]
fn marked_text_and_emoji_are_committed_once(cx: &mut TestAppContext) {
    let dir = fixture();
    let (view, cx) = open(&dir, cx);
    let search = view.read_with(cx, |sheet, _| sheet.search_input.clone());
    cx.update(|window, cx| {
        search.update(cx, |input, cx| {
            input.replace_and_mark_text_in_range(None, "zhong", Some(5..5), window, cx);
            assert_eq!(input.marked_text_range(window, cx), Some(0..5));
        })
    });
    cx.simulate_keystrokes("tab right escape");
    view.read_with(cx, |sheet, _| {
        assert_eq!(sheet.browse.scope, Scope::Clipboard);
        assert_eq!(sheet.query, "zhong");
        assert!(sheet.shown);
    });
    cx.update(|window, cx| {
        search.update(cx, |input, cx| {
            input.replace_text_in_range(None, "中🦀", window, cx);
            assert_eq!(
                input.selected_text_range(false, window, cx).unwrap().range,
                3..3
            );
            assert!(!input.is_composing());
        })
    });
    cx.simulate_keystrokes("backspace");
    view.read_with(cx, |sheet, _| assert_eq!(sheet.query, "中"));
    click(cx, "clear-query", Modifiers::none());
    assert_eq!(cx.debug_bounds("search").unwrap().size.width, px(280.));
    view.read_with(cx, |sheet, _| assert!(sheet.query.is_empty()));
}

#[gpui::test]
fn menu_facets_tab_scopes_and_stack_members_follow_swift(cx: &mut TestAppContext) {
    let dir = fixture();
    let (view, cx) = open(&dir, cx);
    click(cx, "Type", Modifiers::none());
    assert!(cx.debug_bounds("popup").is_some());
    click(cx, "menu-row-2", Modifiers::none());
    view.read_with(cx, |sheet, _| {
        assert_eq!(sheet.items().len(), 1);
        assert_eq!(sheet.items()[0].kind, "link");
        assert_eq!(
            sheet.facets.kinds,
            [(ItemKind::Text, 2), (ItemKind::Link, 1)]
        );
    });
    click(cx, "Type", Modifiers::none());
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |sheet, _| assert!(sheet.shown && sheet.popup.is_none()));
    cx.simulate_keystrokes("tab");
    view.read_with(cx, |sheet, _| {
        assert!(!sheet.browse.filtered());
        assert_eq!(sheet.items()[0].title, "Stack");
    });
    click(cx, "card-0", Modifiers::none());
    view.read_with(cx, |sheet, _| {
        assert_eq!(
            sheet
                .items()
                .iter()
                .map(|i| i.title.as_str())
                .collect::<Vec<_>>(),
            ["PDF", "Image"]
        )
    });
    click(cx, "back", Modifiers::none());
    click(cx, "library-menu", Modifiers::none());
    cx.simulate_keystrokes("down down enter");
    view.read_with(cx, |sheet, _| {
        assert_eq!(sheet.library_title(), "Receipts");
        assert_eq!(sheet.items()[0].title, "Report");
    });
    click(cx, "Library", Modifiers::none());
    view.read_with(cx, |sheet, _| assert_eq!(sheet.library_title(), "Receipts"));
    click(cx, "library-menu", Modifiers::none());
    cx.simulate_keystrokes("up enter");
    view.read_with(cx, |sheet, _| {
        assert_eq!(sheet.browse.scope, Scope::RecentlyDeleted);
        assert_eq!(sheet.items()[0].title, "Last");
    });
    cx.simulate_keystrokes("cmd-right shift-tab");
    view.read_with(cx, |sheet, _| {
        assert_eq!(sheet.browse.scope, Scope::Library)
    });
    for (term, item) in [("代码", "Project"), ("invoice", "Report")] {
        replace_search(&view, cx, term);
        view.read_with(cx, |sheet, _| assert_eq!(sheet.items()[0].title, item));
    }
    cx.simulate_keystrokes("cmd-left");
    view.read_with(cx, |sheet, _| assert_eq!(sheet.query, "invoice"));
    cx.update(|window, cx| {
        view.update(cx, |sheet, cx| {
            sheet.hide(window, cx);
            sheet.show(Zone::Clipboard, window, cx);
            assert!(sheet.query.is_empty());
        })
    });
}

#[gpui::test]
fn search_results_scroll_highlight_and_ordered_selection_update_together(cx: &mut TestAppContext) {
    let dir = fixture();
    let db = Connection::open(dir.path().join("wdrop.sqlite")).unwrap();
    db.execute_batch("DELETE FROM item WHERE zone='clipboard'; BEGIN")
        .unwrap();
    let prefix = "Example content for a card.\n".repeat(60);
    for index in 0..500 {
        let text = if index % 20 == 0 {
            format!("{prefix}needle {index}")
        } else {
            format!("ordinary {index}\n{prefix}")
        };
        db.execute("INSERT INTO item(searchText) VALUES(?)", [text])
            .unwrap();
    }
    db.execute_batch("INSERT INTO item_fts(item_fts) VALUES ('rebuild'); COMMIT")
        .unwrap();
    let (view, cx) = open(&dir, cx);
    for (query, count) in [
        ("ordinary", 475),
        ("", 500),
        ("needle", 25),
        ("", 500),
        ("ordinary", 475),
    ] {
        view.update(cx, |sheet, cx| {
            sheet.scroll.set_offset(point(px(-25_000.), px(0.)));
            cx.notify();
        });
        cx.run_until_parked();
        replace_search(&view, cx, query);
        view.read_with(cx, |sheet, _| {
            assert_eq!(sheet.items().len(), count, "{query}");
            assert_eq!(sheet.selection.current(), Some(0));
            assert_eq!(sheet.scroll.offset().x, px(0.));
            assert_eq!(sheet.highlight, SearchHighlight::new(query));
            if query == "needle" {
                let first = &sheet.items()[0];
                assert!(!first.search_text.contains("needle"));
                assert!(
                    sheet.previews[&first.row_id]
                        .as_ref()
                        .unwrap()
                        .contains("needle")
                );
                assert!(sheet.previews.len() < count);
            }
        });
        assert!(
            cx.debug_bounds("cards")
                .unwrap()
                .contains(&cx.debug_bounds("card-0").unwrap().center())
        );
    }
    cx.simulate_keystrokes("right right shift-left shift-left");
    let ids = view.read_with(cx, |sheet, _| {
        assert_eq!(sheet.selection.ordered, [2, 1, 0]);
        sheet
            .selection
            .ordered
            .iter()
            .map(|&i| sheet.items()[i].row_id)
            .collect::<Vec<_>>()
    });
    db.execute_batch("INSERT INTO item(searchText) VALUES('ordinary new'); INSERT INTO item_fts(item_fts) VALUES('rebuild');").unwrap();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    view.read_with(cx, |sheet, _| {
        assert_eq!(sheet.items().len(), 476);
        assert_eq!(
            sheet
                .selection
                .ordered
                .iter()
                .map(|&i| sheet.items()[i].row_id)
                .collect::<Vec<_>>(),
            ids
        );
    });
    cx.simulate_keystrokes("cmd-f x y z cmd-f n e e d l e");
    view.read_with(cx, |sheet, _| {
        assert_eq!(sheet.query, "needle");
        assert_eq!(sheet.items().len(), 25);
    });
    replace_search(&view, cx, "not-a-result");
    view.read_with(cx, |sheet, _| assert!(sheet.selection.ordered.is_empty()));
    assert!(cx.debug_bounds("empty").is_some());
}

#[gpui::test]
fn recovery_retries_from_disk_even_when_new_recording_is_disabled(cx: &mut TestAppContext) {
    use wdrop_persistence::{
        ClipboardQueue, DatabaseReader, DatabaseWriter, PendingClipboardCapture, Representation,
    };
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths {
        root: dir.path().to_owned(),
    };
    DatabaseWriter::open(&paths.database()).unwrap();
    let db = Connection::open(paths.database()).unwrap();
    db.execute_batch(
        "CREATE TRIGGER blocked BEFORE INSERT ON item BEGIN SELECT RAISE(ABORT,'blocked'); END",
    )
    .unwrap();
    let queue = ClipboardQueue::new(paths.clone());
    let policy = wdrop_domain::RegisteredPreferenceDefaults {
        records_clipboard: false,
        ..Default::default()
    };
    queue
        .enqueue(PendingClipboardCapture {
            capture_id: uuid::Uuid::new_v4(),
            captured_at: chrono::Utc::now(),
            formats: vec![Representation::plain_text("saved before restart")],
            file_paths: Vec::new(),
            source_app: None,
            source_app_name: None,
        })
        .unwrap();
    assert!(queue.flush(&policy, chrono::Utc::now()).is_err());
    drop(queue);
    let (sheet, cx) = open(&dir, cx);
    sheet.update(cx, |sheet, cx| {
        sheet.writable = true;
        sheet.apply_preferences(policy, cx);
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(4));
    click(cx, "save-failure", Modifiers::none());
    assert_eq!(
        cx.pending_prompt(),
        Some((
            "Can't Save · Recording Paused".into(),
            "Pending items are kept. Free up disk space or reconnect the storage, then retry."
                .into(),
        ))
    );
    cx.simulate_prompt_answer("Cancel");
    db.execute_batch("DROP TRIGGER blocked").unwrap();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    let reader = DatabaseReader::open(&paths.database()).unwrap();
    assert!(reader.recent_items("clipboard", 10).unwrap().is_empty());
    sheet.update(cx, |sheet, cx| sheet.pause(None, cx));
    cx.run_until_parked();
    click(cx, "save-failure", Modifiers::none());
    cx.simulate_prompt_answer("Retry Saving");
    cx.run_until_parked();
    let items = reader.recent_items("clipboard", 10).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].title, "saved before restart");
    sheet.read_with(cx, |sheet, _| {
        assert!(sheet.paused && !sheet.pending_save_failure() && sheet.monitor.is_none());
        assert_eq!(sheet.items()[0].title, "saved before restart");
    });
    click(cx, "resume-recording", Modifiers::none());
    sheet.read_with(cx, |sheet, _| {
        assert!(!sheet.paused && sheet.monitor.is_none())
    });
}
