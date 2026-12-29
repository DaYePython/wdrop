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
    #[cfg(all(windows, feature = "native-smoke"))]
    Platform::isolate_smoke_preferences();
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

fn advance_frame(cx: &mut VisualTestContext, duration: Duration) {
    cx.executor().advance_clock(duration);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

#[gpui::test]
fn filters_animate_only_committed_results_and_search_cancels_scroll(cx: &mut TestAppContext) {
    let directory = fixture();
    let (sheet, cx) = open(&directory, cx);
    cx.simulate_resize(size(px(500.), px(316.)));
    cx.run_until_parked();
    sheet.update(cx, |sheet, cx| {
        sheet.choose(Choice::Kind(ItemKind::Text), cx);
        sheet.choose(Choice::Kind(ItemKind::Link), cx);
        assert!(sheet.motion.results.is_none());
    });
    cx.run_until_parked();
    sheet.read_with(cx, |sheet, cx| {
        assert_eq!(sheet.items().len(), 1);
        assert_eq!(sheet.items()[0].kind, "link");
        assert!(
            sheet
                .motion
                .results
                .unwrap()
                .running(cx.background_executor().now())
        );
        assert!(sheet.motion.reflow.is_none());
    });
    sheet.update(cx, |sheet, cx| sheet.choose(Choice::AllTypes, cx));
    cx.run_until_parked();
    advance_frame(cx, motion::FADE.duration());
    cx.simulate_keystrokes("right right");
    advance_frame(cx, Duration::from_millis(70));
    sheet.read_with(cx, |sheet, _| assert!(sheet.scroll.offset().x < px(0.)));
    replace_search(&sheet, cx, "wa");
    advance_frame(cx, motion::SCROLL.duration());
    sheet.read_with(cx, |sheet, _| {
        assert!(sheet.motion.scroll.is_none());
        assert!(sheet.motion.results.is_none());
        assert_eq!(sheet.scroll.offset().x, px(0.));
    });
}

#[gpui::test]
fn reflow_keeps_identity_skips_reordering_and_drops_hidden_cards(cx: &mut TestAppContext) {
    let directory = fixture();
    let (sheet, cx) = open(&directory, cx);
    sheet.read_with(cx, |sheet, cx| {
        let mut items = sheet.items().to_vec();
        let mut reordered = items.clone();
        reordered.reverse();
        assert!(sheet_motion::Reflow::between(&items, &reordered, 0..3, cx).is_none());
        items[0].is_sensitive = true;
        let change = sheet_motion::Reflow::between(&items, &items[2..], 0..3, cx).unwrap();
        assert_eq!(change.removed.len(), 1);
        assert_eq!(change.removed[0].0, 1);
        assert_eq!(change.origins[&(items[2].row_id, items[2].id)], Some(2));
        let mut replaced = items.clone();
        replaced[1].id = Some(uuid::Uuid::new_v4());
        let change = sheet_motion::Reflow::between(&items, &replaced, 0..2, cx).unwrap();
        assert_eq!(change.origins[&(items[1].row_id, replaced[1].id)], None);
        assert!(sheet_motion::Reflow::between(&items, &items[..2], 0..2, cx).is_none());
    });
}

#[gpui::test]
fn reduced_motion_uses_final_geometry_and_does_not_scroll_after_input(cx: &mut TestAppContext) {
    let directory = fixture();
    let (sheet, cx) = open(&directory, cx);
    motion::REDUCED_OVERRIDE.set(Some(true));
    cx.simulate_resize(size(px(500.), px(316.)));
    cx.run_until_parked();
    cx.simulate_keystrokes("right right");
    let right = cx.debug_bounds("card-2").unwrap();
    assert!(cx.debug_bounds("cards").unwrap().contains(&right.center()));
    assert_eq!(right.top(), cx.debug_bounds("card-1").unwrap().top());
    sheet.read_with(cx, |sheet, _| assert!(sheet.motion.scroll.is_none()));
    cx.simulate_resize(size(px(1440.), px(316.)));
    cx.simulate_keystrokes("cmd-f");
    assert_eq!(cx.debug_bounds("search").unwrap().size.width, px(280.));
    motion::REDUCED_OVERRIDE.set(None);
}

#[cfg(windows)]
#[gpui::test]
fn sheet_reuses_image_until_the_row_is_replaced(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("wdrop.sqlite");
    let writer = wdrop_persistence::DatabaseWriter::open(&database).unwrap();
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(640, 320, image::Rgba([20, 40, 60, 255]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    writer
        .save_clipboard(
            &[wdrop_domain::Representation {
                item_index: 0,
                type_id: "public.png".into(),
                data: bytes.into_inner(),
            }],
            None,
            None,
        )
        .unwrap();
    let (view, cx) = open(&directory, cx);
    let thumbnail = |sheet: &SheetWindow| {
        let media = &sheet.media[&sheet.items()[0].row_id].1;
        assert_eq!(media.pixels, Some((640, 320)));
        let image = media.thumbnail.clone().unwrap();
        assert_eq!(image.size(0).width.0, 480);
        assert_eq!(image.size(0).height.0, 240);
        assert_eq!(&image.as_bytes(0).unwrap()[..4], &[60, 40, 20, 255]);
        image
    };
    let first = view.read_with(cx, |sheet, _| thumbnail(sheet));
    cx.update(|window, cx| {
        view.update(cx, |sheet, cx| {
            sheet.hide(window, cx);
            sheet.show(Zone::Clipboard, window, cx);
        });
    });
    cx.run_until_parked();
    view.read_with(cx, |sheet, _| {
        assert!(std::sync::Arc::ptr_eq(&first, &thumbnail(sheet)));
    });
    Connection::open(&database)
        .unwrap()
        .execute("UPDATE item SET id = randomblob(16)", [])
        .unwrap();
    view.update(cx, |sheet, cx| sheet.refresh(true, cx));
    cx.run_until_parked();
    view.read_with(cx, |sheet, _| {
        assert!(!std::sync::Arc::ptr_eq(&first, &thumbnail(sheet)));
    });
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

#[cfg(all(windows, feature = "native-smoke"))]
#[test]
#[ignore = "需要交互式 Windows 桌面和 GPU"]
fn shake_drop_uses_the_active_display_without_activating_the_sheet() {
    Platform::isolate_smoke_preferences();
    let directory = tempfile::tempdir().unwrap();
    let paths = AppPaths {
        root: directory.path().to_owned(),
    };
    wdrop_persistence::DatabaseWriter::open(&paths.database())
        .unwrap()
        .create_collection("资料")
        .unwrap();
    let (send, received) = std::sync::mpsc::channel();
    Application::new().run(move |cx| {
        TextInput::bind_keys(cx);
        let handle =
            open_sheet(paths, Zone::Shelf, SheetCardSize::Medium, true, false, cx).unwrap();
        cx.set_global(Runtime(handle));
        handle
            .update(cx, |sheet, window, cx| {
                sheet.begin_shake_drop(Hover::default(), window, cx);
            })
            .unwrap();
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            handle
                .update(cx, |sheet, window, cx| {
                    let display = window.display(cx).unwrap().bounds().size;
                    let viewport = window.viewport_size();
                    let active = window.is_window_active();
                    let shaken = sheet.shown
                        && sheet.drop_session.as_ref().is_some_and(|session| {
                            session.shaken && session.collections.len() == 1
                        });
                    send.send((display, viewport, active, shaken)).unwrap();
                    sheet.hide(window, cx);
                })
                .unwrap();
            cx.update(|cx| cx.quit()).unwrap();
        })
        .detach();
    });
    let (display, viewport, active, shaken) = received.try_recv().unwrap();
    println!("屏幕={display:?} 视图={viewport:?} 激活={active} 投放态={shaken}");
    assert!((f32::from(viewport.width - display.width)).abs() < 1.);
    assert!(shaken && !active);
}

#[gpui::test]
fn drop_targets_match_the_rendered_sheet_and_restore_cards_on_exit(cx: &mut TestAppContext) {
    let dir = fixture();
    let (view, cx) = open(&dir, cx);
    let collections: Vec<_> = (1..=6)
        .map(|index| ([index; 16], "资料".repeat(20), "blue".to_owned()))
        .collect();
    let entered = DropEvent::Entered {
        hover: Hover {
            files: 1,
            supported: true,
            ..Default::default()
        },
        collections: collections.clone(),
        selection: DropSelection::default(),
    };
    view.update(cx, |sheet, cx| sheet.update_drop_event(entered.clone(), cx));
    for (width, height) in [(1440., 316.), (900., 280.), (2560., 362.)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        let layout = DropLayout::new(width, height, collections.len());
        let hit = |position: gpui::Point<gpui::Pixels>| {
            layout.target_at(position.x.into(), position.y.into(), &collections)
        };
        let shelf = cx.debug_bounds("drop-shelf").unwrap();
        let library = cx.debug_bounds("drop-library").unwrap();
        let footer = cx.debug_bounds("drop-indicator").unwrap();
        assert_eq!(shelf.left(), px(28.));
        assert_eq!(library.right(), px(width - 28.));
        assert_eq!(library.left() - shelf.right(), px(14.));
        assert_eq!(footer.size.width, px(width - 56.));
        assert_eq!(shelf.top(), px(DropLayout::TOP));
        assert_eq!(shelf.bottom(), px(height - DropLayout::BOTTOM));
        assert_eq!(footer.bottom(), px(height - 16.));
        assert_eq!(hit(shelf.center()), Some(DropTarget::Shelf));
        assert_eq!(hit(library.center()), Some(DropTarget::Library));
        assert_eq!(hit(footer.center()), None);
        assert_eq!(hit(point(px(width / 2.), shelf.center().y)), None);
        assert_eq!(hit(point(shelf.center().x, px(50.))), None);
        for (index, selector) in [
            (1, "drop-folder-0"),
            (3, "drop-folder-2"),
            (6, "drop-folder-5"),
        ] {
            let folder = cx.debug_bounds(selector).unwrap();
            assert_eq!(
                hit(folder.center()),
                Some(DropTarget::Collection([index; 16]))
            );
        }
    }
    view.update(cx, |sheet, cx| {
        sheet.update_drop_event(DropEvent::Exited, cx)
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("sheet-tabs").is_some());
    view.update(cx, |sheet, cx| {
        sheet.update_drop_event(entered, cx);
        let session = sheet.drop_session.as_mut().unwrap();
        session.shaken = true;
        session.selection.target = Some(DropTarget::Shelf);
        sheet.update_drop_event(DropEvent::Exited, cx);
        assert_eq!(
            sheet.drop_session.as_ref().unwrap().selection,
            DropSelection::default()
        );
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("drop-shelf").is_some());
    view.update(cx, |sheet, cx| {
        sheet.update_drop_event(DropEvent::Dropped, cx)
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("sheet-tabs").is_some());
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
    advance_frame(cx, motion::NAVIGATION.duration());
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
    assert!(writable.is_none() && !root.exists());
    std::fs::create_dir(&root).unwrap();
    let db = Connection::open(paths.database()).unwrap();
    db.execute_batch("CREATE TABLE grdb_migrations(identifier TEXT PRIMARY KEY); INSERT INTO grdb_migrations VALUES('v18');").unwrap();
    drop(db);
    let original = std::fs::read(paths.database()).unwrap();
    let (paths, writable) = prepare_store(Some(root)).unwrap();
    assert!(writable.is_none());
    assert_eq!(original, std::fs::read(paths.database()).unwrap());
    assert!(!paths.root.join("backups").exists());
}

#[gpui::test]
fn direct_typing_editing_and_reopening_use_the_panel_input_handler(cx: &mut TestAppContext) {
    let dir = fixture();
    let (view, cx) = open(&dir, cx);
    assert_eq!(cx.debug_bounds("search").unwrap().size.width, px(30.));
    cx.simulate_keystrokes("w a");
    advance_frame(cx, Duration::from_millis(90));
    if !motion::reduced() {
        let width = cx.debug_bounds("search").unwrap().size.width;
        assert!(width > px(30.) && width < px(280.));
    }
    advance_frame(cx, motion::SEARCH.duration());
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

#[cfg(windows)]
#[gpui::test]
fn ime_start_without_key_down_focuses_search_before_candidate_selection(cx: &mut TestAppContext) {
    let dir = fixture();
    let (view, cx) = open(&dir, cx);
    let search = view.read_with(cx, |sheet, _| sheet.search_input.clone());
    cx.update(|window, cx| {
        search.update(cx, |input, cx| {
            input.selected_text_range(true, window, cx).unwrap();
            assert!(!input.focus_handle().is_focused(window));
            input.selected_text_range(false, window, cx).unwrap();
            assert!(input.focus_handle().is_focused(window));
            assert!(input.text().is_empty());
        });
    });
    cx.run_until_parked();
    advance_frame(cx, motion::SEARCH.duration());
    assert_eq!(cx.debug_bounds("search").unwrap().size.width, px(280.));
    cx.update(|window, cx| {
        search.update(cx, |input, cx| {
            input.replace_and_mark_text_in_range(None, "ni", Some(2..2), window, cx);
            assert_eq!(input.marked_text_range(window, cx), Some(0..2));
        });
    });
    for key in ["space", "enter"] {
        cx.simulate_event(KeyDownEvent {
            keystroke: gpui::Keystroke::parse(key).unwrap(),
            is_held: false,
        });
    }
    cx.update(|_, cx| {
        let sheet = view.read(cx);
        assert!(sheet.search_input.read(cx).is_composing());
        assert!(sheet.quick_look.is_none() && sheet.export_task.is_none());
        assert_eq!(sheet.query, "ni");
    });
    cx.update(|window, cx| {
        search.update(cx, |input, cx| {
            input.replace_text_in_range(None, "你", window, cx);
            assert!(!input.is_composing());
        });
    });
    view.read_with(cx, |sheet, _| assert_eq!(sheet.query, "你"));
}

#[cfg(windows)]
#[gpui::test]
fn space_starts_search_and_is_preserved_in_an_empty_field(cx: &mut TestAppContext) {
    let dir = fixture();
    let (view, cx) = open(&dir, cx);
    cx.simulate_keystrokes("space w space");
    view.read_with(cx, |sheet, _| {
        assert_eq!(sheet.query, " w ");
        assert!(sheet.quick_look.is_none());
    });
    cx.simulate_keystrokes("escape cmd-f space");
    view.read_with(cx, |sheet, _| {
        assert_eq!(sheet.query, " ");
        assert!(sheet.quick_look.is_none());
    });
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
    advance_frame(cx, motion::SEARCH.duration());
    click(cx, "clear-query", Modifiers::none());
    assert_eq!(cx.debug_bounds("search").unwrap().size.width, px(280.));
    view.read_with(cx, |sheet, _| assert!(sheet.query.is_empty()));
}

#[gpui::test]
fn library_headers_follow_the_current_collection_and_stack_parent(cx: &mut TestAppContext) {
    let dir = fixture();
    let db = Connection::open(dir.path().join("wdrop.sqlite")).unwrap();
    db.execute_batch(
        "
        ALTER TABLE itemCollection ADD COLUMN color TEXT DEFAULT 'blue';
        ALTER TABLE collectionItem ADD COLUMN addedAt INTEGER DEFAULT 1;
        INSERT INTO itemCollection VALUES (2, randomblob(16), 'Other', 'orange');
        INSERT INTO collectionItem VALUES (2, 1, 1), (1, 5, 2);
        UPDATE item SET zone='library' WHERE rowID IN (5,6,7);
        UPDATE item SET isSensitive=1 WHERE rowID=1;
    ",
    )
    .unwrap();
    let (view, cx) = open(&dir, cx);
    click(cx, "Library", Modifiers::none());
    view.read_with(cx, |sheet, _| {
        assert_eq!(sheet.header_color(1), Some(gpui::rgb(0xb85a00)));
        assert_eq!(sheet.header_color(2), None);
    });
    click(cx, "card-0", Modifiers::none());
    view.read_with(cx, |sheet, _| {
        assert_eq!(sheet.items()[0].title, "PDF");
        assert_eq!(sheet.header_color(6), Some(gpui::rgb(0x2b6cd4)));
    });
    click(cx, "back", Modifiers::none());
    view.update(cx, |sheet, cx| {
        sheet.choose(Choice::View(Scope::Collection(uuid::Uuid::nil())), cx)
    });
    cx.run_until_parked();
    view.read_with(cx, |sheet, _| {
        assert_eq!(sheet.header_color(1), Some(gpui::rgb(0x2b6cd4)))
    });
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
            allow_external_processing: true,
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

#[gpui::test]
fn card_shortcuts_pin_delete_and_undo_only_in_writable_sheet(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let writer = wdrop_persistence::DatabaseWriter::open(&dir.path().join("wdrop.sqlite")).unwrap();
    for text in ["First", "Second"] {
        writer.save_clipboard_text(text, None, None).unwrap();
    }
    let (view, cx) = open(&dir, cx);
    cx.simulate_keystrokes("cmd-p cmd-backspace");
    view.read_with(cx, |sheet, _| assert_eq!(sheet.items().len(), 2));
    view.update(cx, |sheet, _| sheet.writable = true);
    cx.simulate_keystrokes("shift-right cmd-p");
    cx.run_until_parked();
    view.read_with(cx, |sheet, _| assert!(sheet.items().is_empty()));
    cx.simulate_keystrokes("cmd-z");
    cx.run_until_parked();
    view.read_with(cx, |sheet, _| assert_eq!(sheet.items().len(), 2));
    cx.simulate_keystrokes("cmd-backspace");
    cx.run_until_parked();
    view.read_with(cx, |sheet, _| assert_eq!(sheet.items().len(), 1));
    cx.simulate_keystrokes("cmd-z");
    cx.run_until_parked();
    view.read_with(cx, |sheet, _| assert_eq!(sheet.items().len(), 2));
}

#[gpui::test]
fn collection_prompt_creates_a_collection_from_the_sheet(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("wdrop.sqlite");
    let writer = wdrop_persistence::DatabaseWriter::open(&database).unwrap();
    writer.save_clipboard_text("Existing", None, None).unwrap();
    drop(writer);
    cx.update(TextInput::bind_keys);
    let (view, cx) = cx.add_window_view(|window, cx| {
        SheetWindow::new(
            database.clone(),
            Zone::Clipboard,
            SheetCardSize::Medium,
            false,
            window,
            cx,
        )
    });
    cx.simulate_resize(size(px(1440.), px(316.)));
    cx.run_until_parked();
    view.update(cx, |sheet, cx| {
        sheet.writable = true;
        sheet.selection.select(0);
        sheet.new_collection(cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("text-prompt-modal").is_some());
    assert!(cx.debug_bounds("prompt-name").is_some());
    let input_focus = view.read_with(cx, |sheet, cx| {
        sheet
            .collection_prompt
            .as_ref()
            .expect("collection prompt")
            .prompt
            .primary_input()
            .read(cx)
            .focus_handle()
            .clone()
    });
    cx.update(|window, _| assert!(input_focus.is_focused(window)));
    let input = view.read_with(cx, |sheet, _| {
        sheet
            .collection_prompt
            .as_ref()
            .expect("collection prompt")
            .prompt
            .primary_input()
            .clone()
    });
    input.update(cx, |input, cx| input.set_text("Shared Collection", cx));
    view.read_with(cx, |sheet, cx| {
        assert_eq!(sheet.selected_cards().len(), 1);
        let prompt = sheet.collection_prompt.as_ref().expect("collection prompt");
        assert_eq!(
            prompt.prompt.primary_input().read(cx).text(),
            "Shared Collection"
        );
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.run_until_parked();
    let connection = Connection::open(&database).unwrap();
    let name: String = connection
        .query_row(
            "SELECT name FROM itemCollection WHERE name = ?1",
            ["Shared Collection"],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(name, "Shared Collection");
    let item_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM collectionItem AS ci JOIN itemCollection AS c ON c.rowID = ci.collectionRowID WHERE c.name = ?1",
            [&name],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(item_count, 1);
    view.update(cx, |sheet, cx| sheet.new_collection(cx));
    cx.run_until_parked();
    let input = view.read_with(cx, |sheet, _| {
        sheet
            .collection_prompt
            .as_ref()
            .expect("collection prompt")
            .prompt
            .primary_input()
            .clone()
    });
    input.update(cx, |input, cx| input.set_text("Canceled Collection", cx));
    view.read_with(cx, |sheet, cx| {
        assert_eq!(
            sheet
                .collection_prompt
                .as_ref()
                .expect("collection prompt")
                .prompt
                .primary_input()
                .read(cx)
                .text(),
            "Canceled Collection"
        );
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    let canceled_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM itemCollection WHERE name = ?1",
            ["Canceled Collection"],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(canceled_count, 0);
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn escape_closes_quick_look_before_sheet(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let db = wdrop_persistence::DatabaseWriter::open(&dir.path().join("wdrop.sqlite")).unwrap();
    db.save_clipboard_text("Preview", None, None).unwrap();
    let (view, cx) = open(&dir, cx);
    cx.simulate_keystrokes("space escape");
    view.read_with(cx, |sheet, _| assert!(sheet.shown));
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |sheet, _| assert!(!sheet.shown));
}

#[gpui::test]
fn card_context_menu_opens_up_from_click_x_and_card_midline(cx: &mut TestAppContext) {
    let dir = fixture();
    let (view, cx) = open(&dir, cx);
    view.update(cx, |sheet, _| sheet.writable = true);
    for (card, offset) in [("card-1", 12.), ("card-0", 190.)] {
        let bounds = cx.debug_bounds(card).unwrap();
        let click = point(bounds.left() + px(offset), bounds.top() + px(offset));
        cx.simulate_mouse_down(click, gpui::MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(click, gpui::MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
        let menu = cx.debug_bounds("popup").unwrap();
        assert_eq!(menu.left(), click.x);
        assert_eq!(menu.bottom(), bounds.center().y);
        cx.simulate_keystrokes("escape");
    }
}

fn context_click(cx: &mut VisualTestContext, selector: &'static str) {
    let position = cx.debug_bounds(selector).unwrap().center();
    cx.simulate_mouse_down(position, gpui::MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(position, gpui::MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("popup").is_some());
}

fn choose_menu_entry(view: &Entity<SheetWindow>, cx: &mut VisualTestContext, title: &str) {
    let steps = view.read_with(cx, |sheet, _| {
        let popup = sheet.popup.as_ref().expect("card menu");
        popup
            .selectable_titles()
            .position(|entry| entry == title)
            .map(|index| index + 1)
            .unwrap_or_else(|| {
                let available = popup.selectable_titles().collect::<Vec<_>>();
                panic!("Missing menu entry {title:?}; available: {available:?}")
            })
    });
    let mut keys = vec!["down"; steps];
    keys.push("enter");
    cx.simulate_keystrokes(&keys.join(" "));
    cx.run_until_parked();
}

#[gpui::test]
fn sensitive_card_reveals_on_selection_or_hover(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let writer = wdrop_persistence::DatabaseWriter::open(&dir.path().join("wdrop.sqlite")).unwrap();
    writer.save_clipboard_text("Other", None, None).unwrap();
    writer
        .save_clipboard_text("Private note", Some("com.apple.Notes"), Some("Notes"))
        .unwrap();
    let (view, cx) = open(&dir, cx);
    view.update(cx, |s, _| s.writable = true);
    let id = view.read_with(cx, |s, _| s.items()[0].row_id);
    let center = cx.debug_bounds("card-0").unwrap().center();
    let outside = point(px(1.), px(1.));
    cx.simulate_mouse_move(center, None, Modifiers::none());
    context_click(cx, "card-0");
    choose_menu_entry(&view, cx, "Mark as Sensitive");
    view.read_with(cx, |s, _| {
        assert!(s.shown && s.items()[0].is_sensitive);
        assert_eq!(s.selection.current(), Some(0));
        assert_eq!(s.hovered, None);
    });
    view.read_with(cx, |s, _| assert!(s.media.contains_key(&id)));
    assert!(cx.debug_bounds("text-2").is_some());
    cx.simulate_keystrokes("right");
    cx.run_until_parked();
    assert!(cx.debug_bounds("masked-2").is_some());
    for (position, hovered) in [(outside, None), (center, Some(id)), (outside, None)] {
        cx.simulate_mouse_move(position, None, Modifiers::none());
        cx.run_until_parked();
        view.read_with(cx, |s, _| {
            assert_eq!(s.hovered, hovered);
            assert_eq!(s.can_preview(0, &s.items()[0]), hovered.is_some());
        });
    }
    cx.simulate_keystrokes("left shift-right");
    cx.run_until_parked();
    view.read_with(cx, |s, _| {
        assert_eq!(s.selection.ordered, [0, 1]);
        assert!(s.can_preview(0, &s.items()[0]));
    });
    cx.simulate_keystrokes("left");
    context_click(cx, "card-0");
    choose_menu_entry(&view, cx, "Not Sensitive");
    view.read_with(cx, |s, _| assert!(s.shown && !s.items()[0].is_sensitive));
}

#[gpui::test]
fn context_menu_keeps_selection_order_and_restores_only_the_clicked_deleted_card(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let db = wdrop_persistence::DatabaseWriter::open(&dir.path().join("wdrop.sqlite")).unwrap();
    for title in ["one", "two", "three"] {
        db.add_text(title, None).unwrap();
    }
    let (view, cx) = open(&dir, cx);
    view.update(cx, |s, _| s.writable = true);
    cx.simulate_keystrokes("shift-tab");
    cx.run_until_parked();
    cx.simulate_keystrokes("right shift-left");
    view.read_with(cx, |s, _| assert_eq!(s.selection.ordered, [1, 0]));
    context_click(cx, "card-1");
    view.read_with(cx, |s, _| assert_eq!(s.selection.ordered, [1, 0]));
    cx.simulate_keystrokes("up enter");
    cx.run_until_parked();
    view.read_with(cx, |s, _| assert_eq!(s.items().len(), 1));
    click(cx, "library-menu", Modifiers::none());
    cx.simulate_keystrokes("up enter");
    cx.run_until_parked();
    context_click(cx, "card-1");
    let retained = view.read_with(cx, |s, _| s.items()[0].id);
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    view.read_with(cx, |s, _| {
        assert_eq!(s.items().len(), 1);
        assert_eq!(s.items()[0].id, retained);
    });
}

#[gpui::test]
fn hover_and_multi_selection_buttons_follow_their_card_targets(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let writer = wdrop_persistence::DatabaseWriter::open(&dir.path().join("wdrop.sqlite")).unwrap();
    for text in ["First", "Second", "Third"] {
        writer.save_clipboard_text(text, None, None).unwrap();
    }
    let (view, cx) = open(&dir, cx);
    view.update(cx, |s, _| s.writable = true);
    let target = cx.debug_bounds("card-1").unwrap().center();
    cx.simulate_mouse_move(target, None, Modifiers::none());
    cx.run_until_parked();
    let pin = cx.debug_bounds("card-pin").unwrap();
    let more = cx.debug_bounds("card-more").unwrap();
    let card = cx.debug_bounds("card-1").unwrap();
    assert_eq!(pin.size, size(px(24.), px(24.)));
    assert_eq!(pin.size, more.size);
    assert_eq!(pin.top(), card.top() + px(48.));
    assert_eq!(pin.right() + px(2.), more.left());
    assert_eq!(more.right() + px(8.), card.right());
    click(cx, "card-pin", Modifiers::none());
    view.read_with(cx, |s, _| {
        assert_eq!(
            s.items()
                .iter()
                .map(|i| i.title.as_str())
                .collect::<Vec<_>>(),
            ["Third", "First"]
        )
    });
    cx.simulate_keystrokes("shift-right");
    click(cx, "selection-pin", Modifiers::none());
    view.read_with(cx, |s, _| assert!(s.items().is_empty()));
    cx.simulate_keystrokes("cmd-z");
    cx.run_until_parked();
    view.read_with(cx, |s, _| assert_eq!(s.items().len(), 2));
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn invalid_json_transform_keeps_the_sheet_and_source_text(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let db = wdrop_persistence::DatabaseWriter::open(&dir.path().join("wdrop.sqlite")).unwrap();
    db.save_clipboard_text("unquoted", None, None).unwrap();
    let (view, cx) = open(&dir, cx);
    context_click(cx, "card-0");
    let board = objc2_app_kit::NSPasteboard::pasteboardWithUniqueName();
    view.update(cx, |s, _| s.pasteboard = Some(board.clone()));
    let original_count = board.changeCount();
    // Last read-only command opens Transform Text. Format JSON is fourth.
    cx.simulate_keystrokes("up right");
    cx.run_until_parked();
    assert!(cx.debug_bounds("menu-row-9").is_some());
    cx.simulate_keystrokes("down down down down enter");
    cx.run_until_parked();
    view.read_with(cx, |s, _| {
        assert_eq!(s.notice.as_deref(), Some("This text isn't valid JSON"));
        assert!(s.shown);
        assert_eq!(s.items()[0].title, "unquoted");
    });
    assert_eq!(board.changeCount(), original_count);
}

#[gpui::test]
fn storage_menu_converts_reference_without_changing_source(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let file = source.path().join("fixture.txt");
    std::fs::write(&file, b"original").unwrap();
    let writer = wdrop_persistence::DatabaseWriter::open(&dir.path().join("wdrop.sqlite")).unwrap();
    writer
        .save_clipboard_files(std::slice::from_ref(&file), None, None)
        .unwrap();
    let (view, cx) = open(&dir, cx);
    view.update(cx, |s, _| s.writable = true);
    context_click(cx, "card-0");
    choose_menu_entry(&view, cx, "Storage");
    choose_menu_entry(&view, cx, "Convert to Copy");
    view.read_with(cx, |s, _| {
        assert_eq!(s.items()[0].storage, wdrop_domain::StorageMode::Copy)
    });
    assert_eq!(std::fs::read(&file).unwrap(), b"original");
    std::fs::write(&file, b"new bytes").unwrap();
    view.update(cx, |s, _| s.fixture_path = Some(source.path().to_owned()));
    context_click(cx, "card-0");
    choose_menu_entry(&view, cx, "Storage");
    choose_menu_entry(&view, cx, "Export To");
    assert_eq!(std::fs::read(&file).unwrap(), b"new bytes");
    assert_eq!(
        std::fs::read(source.path().join("fixture 2.txt")).unwrap(),
        b"original"
    );
}

#[gpui::test]
fn storage_menu_detects_a_missing_file_on_hover(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let file = source.path().join("lost.txt");
    std::fs::write(&file, b"fixture").unwrap();
    let writer = wdrop_persistence::DatabaseWriter::open(&dir.path().join("wdrop.sqlite")).unwrap();
    writer
        .save_clipboard_files(std::slice::from_ref(&file), None, None)
        .unwrap();
    let (view, cx) = open(&dir, cx);
    std::fs::remove_file(&file).unwrap();
    let pos = cx.debug_bounds("card-0").unwrap().center();
    cx.simulate_mouse_move(pos, None, Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("card-relocate").is_none());
    view.update(cx, |s, _| s.writable = true);
    cx.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_mouse_move(pos, None, Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("card-relocate").is_some());
    let found = source.path().join("found.txt");
    std::fs::write(&found, b"fixture").unwrap();
    view.update(cx, |s, _| s.fixture_path = Some(found.clone()));
    click(cx, "card-relocate", Modifiers::none());
    let reader = wdrop_persistence::DatabaseReader::open(&dir.path().join("wdrop.sqlite")).unwrap();
    let row = view.read_with(cx, |s, _| s.items()[0].row_id);
    assert_eq!(
        reader.file_paths(row).unwrap()[0].canonicalize().unwrap(),
        found.canonicalize().unwrap()
    );
}

#[gpui::test]
fn storage_menu_move_requires_confirmation_and_undo_restores_bytes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let file = source.path().join("move.txt");
    std::fs::write(&file, b"fixture").unwrap();
    let writer = wdrop_persistence::DatabaseWriter::open(&dir.path().join("wdrop.sqlite")).unwrap();
    writer
        .save_clipboard_files(std::slice::from_ref(&file), None, None)
        .unwrap();
    let (view, cx) = open(&dir, cx);
    view.update(cx, |s, _| s.writable = true);
    for answer in ["Cancel", "Move into Library"] {
        context_click(cx, "card-0");
        choose_menu_entry(&view, cx, "Storage");
        choose_menu_entry(&view, cx, "Move into Library");
        assert!(file.is_file());
        cx.simulate_prompt_answer(answer);
        cx.run_until_parked();
    }
    assert!(!file.exists());
    cx.simulate_keystrokes("cmd-z");
    cx.run_until_parked();
    assert_eq!(std::fs::read(file).unwrap(), b"fixture");
}
