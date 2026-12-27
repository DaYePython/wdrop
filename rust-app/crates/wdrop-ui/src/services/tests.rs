use super::*;
use chrono::TimeDelta;
use gpui::{TestAppContext, VisualTestContext};
use rusqlite::{Connection, params};
use tempfile::TempDir;
use wdrop_persistence::{DatabaseReader, Representation};

#[test]
fn background_start_requires_a_working_entry_point() {
    assert!(needs_visible_sheet(true, false, false));
    assert!(!needs_visible_sheet(true, true, false));
    assert!(!needs_visible_sheet(true, false, true));
    assert!(!needs_visible_sheet(true, true, true));
    assert!(!needs_visible_sheet(false, false, false));
}

fn disabled() -> RegisteredPreferenceDefaults {
    RegisteredPreferenceDefaults {
        records_clipboard: false,
        ..Default::default()
    }
}

fn open<'a>(
    dir: &TempDir,
    writable: bool,
    cx: &'a mut TestAppContext,
) -> (Entity<SheetWindow>, &'a mut VisualTestContext) {
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut sheet = SheetWindow::new(
            dir.path().join("wdrop.sqlite"),
            Zone::Clipboard,
            SheetCardSize::Medium,
            false,
            window,
            cx,
        );
        sheet.hide(window, cx);
        sheet.writable = writable;
        sheet.apply_preferences(disabled(), cx);
        sheet
    });
    cx.run_until_parked();
    (view, cx)
}

fn copy(text: &str, at: DateTime<Utc>) -> Command {
    Command::Save(Capture {
        at,
        snapshot: ClipboardSnapshot {
            formats: vec![Representation::plain_text(text)],
            file_paths: vec![],
            source_app: None,
            source_app_name: None,
            allow_external_processing: true,
        },
    })
}

#[gpui::test]
fn imported_store_rejects_cleanup_and_clear(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&path).unwrap();
    writer.save_clipboard_text("keep", None, None).unwrap();
    writer.save_clipboard_text("both", None, None).unwrap();
    drop(writer);
    let before = std::fs::read(&path).unwrap();
    let (view, cx) = open(&dir, false, cx);
    let result = view.update(cx, |sheet, cx| {
        sheet.apply_preferences(
            RegisteredPreferenceDefaults {
                clipboard_maximum_item_count: 1,
                ..Default::default()
            },
            cx,
        );
        sheet.clear_history(None, cx)
    });
    cx.executor().advance_clock(STORAGE_INTERVAL);
    assert!(result.try_recv().unwrap().is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let db = DatabaseReader::open(&path).unwrap();
    assert_eq!(db.recent_items("clipboard", 10).unwrap().len(), 2);
}

#[gpui::test]
fn clear_runs_after_the_save_and_before_later_copies(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(&dir, true, cx);
    let path = dir.path().join("wdrop.sqlite");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE removed(title TEXT);
        CREATE TRIGGER track_removal AFTER DELETE ON item BEGIN
            INSERT INTO removed VALUES (OLD.title);
        END;",
    )
    .unwrap();
    let result = view.update(cx, |sheet, cx| {
        let worker = sheet.capture_worker(cx);
        worker.try_send(copy("before", Utc::now())).unwrap();
        let result = sheet.clear_history(None, cx);
        worker.try_send(copy("after", Utc::now())).unwrap();
        result
    });
    cx.run_until_parked();
    result.try_recv().unwrap().unwrap();
    let removed: String = db
        .query_row("SELECT title FROM removed", [], |row| row.get(0))
        .unwrap();
    assert_eq!(removed, "before");
    let rows = DatabaseReader::open(&path)
        .unwrap()
        .recent_items("clipboard", 10)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "after");
}

#[gpui::test]
fn clear_and_retry_respect_pending_capture_time_and_manual_pause(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(&dir, true, cx);
    let path = dir.path().join("wdrop.sqlite");
    let db = Connection::open(&path).unwrap();
    let reader = DatabaseReader::open(&path).unwrap();
    let since = Utc::now() - TimeDelta::hours(1);
    let earlier = since - TimeDelta::seconds(1);
    let fail_insert = "CREATE TRIGGER fail_insert BEFORE INSERT ON item BEGIN
        SELECT RAISE(ABORT, 'fixture save failure'); END;";
    db.execute_batch(fail_insert).unwrap();
    let worker = view.update(cx, |sheet, cx| sheet.capture_worker(cx));
    worker.try_send(copy("earlier", earlier)).unwrap();
    cx.run_until_parked();
    let result = view.update(cx, |sheet, cx| {
        assert!(sheet.pending_save_failure() && sheet.paused);
        sheet.apply_preferences(
            RegisteredPreferenceDefaults {
                clipboard_maximum_item_count: 1,
                ..disabled()
            },
            cx,
        );
        sheet.clear_history(Some(since), cx)
    });
    cx.run_until_parked();
    result.try_recv().unwrap().unwrap();
    db.execute_batch("DROP TRIGGER fail_insert").unwrap();
    view.read_with(cx, |sheet, _| {
        assert!(sheet.pending_save_failure() && sheet.paused);
        sheet.retry_pending_saves();
    });
    cx.run_until_parked();
    assert_eq!(
        reader.recent_items("clipboard", 10).unwrap()[0].title,
        "earlier"
    );
    view.read_with(cx, |sheet, _| {
        assert!(!sheet.paused && !sheet.pending_save_failure())
    });

    db.execute_batch(fail_insert).unwrap();
    worker.try_send(copy("at cutoff", since)).unwrap();
    cx.run_until_parked();
    let result = view.update(cx, |sheet, cx| {
        assert!(sheet.pending_save_failure());
        sheet.pause(None, cx);
        sheet.clear_history(Some(since), cx)
    });
    cx.run_until_parked();
    result.try_recv().unwrap().unwrap();
    db.execute_batch("DROP TRIGGER fail_insert").unwrap();
    view.update(cx, |sheet, cx| {
        assert!(sheet.paused && !sheet.pending_save_failure());
        sheet.resume(cx);
    });
    cx.run_until_parked();
    let check_history = || {
        let rows = reader.recent_items("clipboard", 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "earlier");
        assert_eq!(
            rows[0].created_at,
            earlier.format("%Y-%m-%d %H:%M:%S%.3f").to_string()
        );
    };
    check_history();
    view.update(cx, |sheet, _| {
        sheet.capture_task = None;
        sheet.maintenance_task = None;
    });
    view.update(cx, |sheet, cx| sheet.apply_preferences(disabled(), cx));
    cx.run_until_parked();
    check_history();
    assert_eq!(
        std::fs::read_dir(dir.path().join("clipboard-pending"))
            .unwrap()
            .count(),
        0
    );
}

#[gpui::test]
fn failed_clear_keeps_the_retry_and_successful_clear_discards_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(&dir, true, cx);
    let path = dir.path().join("wdrop.sqlite");
    let db = Connection::open(&path).unwrap();
    let reader = DatabaseReader::open(&path).unwrap();
    DatabaseWriter::open(&path)
        .unwrap()
        .save_clipboard_text("stored", None, None)
        .unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_save BEFORE INSERT ON item BEGIN
            SELECT RAISE(ABORT, 'fixture save failure'); END;
        CREATE TRIGGER fail_clear BEFORE DELETE ON item BEGIN
            SELECT RAISE(ABORT, 'fixture clear failure'); END;",
    )
    .unwrap();
    let result = view.update(cx, |sheet, cx| {
        sheet
            .capture_worker(cx)
            .try_send(copy("pending", Utc::now()))
            .unwrap();
        sheet.clear_history(None, cx)
    });
    cx.run_until_parked();
    assert!(result.try_recv().unwrap().is_err());
    assert_eq!(reader.recent_items("clipboard", 10).unwrap().len(), 1);
    db.execute_batch("DROP TRIGGER fail_clear; DROP TRIGGER fail_save")
        .unwrap();
    let result = view.update(cx, |sheet, cx| {
        assert!(sheet.pending_save_failure() && sheet.paused);
        let result = sheet.clear_history(None, cx);
        sheet.retry_pending_saves();
        result
    });
    cx.run_until_parked();
    result.try_recv().unwrap().unwrap();
    view.read_with(cx, |sheet, _| {
        assert!(!sheet.paused && !sheet.pending_save_failure())
    });
    assert!(reader.recent_items("clipboard", 10).unwrap().is_empty());
}

#[gpui::test]
fn shortening_retention_expires_blocked_copies_before_retry(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(&dir, true, cx);
    let path = dir.path().join("wdrop.sqlite");
    let db = Connection::open(&path).unwrap();
    let worker = view.update(cx, |sheet, cx| sheet.capture_worker(cx));
    for (text, age) in [
        ("-----BEGIN PRIVATE KEY-----", TimeDelta::hours(2)),
        ("ordinary", TimeDelta::days(2)),
    ] {
        view.update(cx, |sheet, cx| sheet.apply_preferences(disabled(), cx));
        db.execute_batch(
            "CREATE TRIGGER block_save BEFORE INSERT ON item BEGIN
            SELECT RAISE(ABORT, 'fixture save failure'); END;",
        )
        .unwrap();
        worker.try_send(copy(text, Utc::now() - age)).unwrap();
        cx.run_until_parked();
        db.execute_batch("DROP TRIGGER block_save").unwrap();
        view.update(cx, |sheet, cx| {
            assert!(sheet.pending_save_failure());
            sheet.apply_preferences(
                RegisteredPreferenceDefaults {
                    clipboard_sensitive_retention_hours: 1,
                    clipboard_retention_days: 1,
                    ..disabled()
                },
                cx,
            );
            sheet.retry_pending_saves();
        });
        cx.run_until_parked();
        view.read_with(cx, |sheet, _| {
            assert!(!sheet.pending_save_failure() && !sheet.paused)
        });
        let reader = DatabaseReader::open(&path).unwrap();
        assert!(reader.recent_items("clipboard", 10).unwrap().is_empty());
    }
}

#[gpui::test]
fn visible_sheet_drops_expired_rows_as_soon_as_the_limit_changes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let writer = DatabaseWriter::open(&dir.path().join("wdrop.sqlite")).unwrap();
    writer.save_clipboard_text("first", None, None).unwrap();
    writer.save_clipboard_text("second", None, None).unwrap();
    let (view, cx) = open(&dir, true, cx);
    cx.update(|window, cx| {
        view.update(cx, |sheet, cx| sheet.show(Zone::Clipboard, window, cx));
    });
    cx.run_until_parked();
    view.update(cx, |sheet, cx| {
        assert_eq!(sheet.items().len(), 2);
        sheet.apply_preferences(
            RegisteredPreferenceDefaults {
                clipboard_maximum_item_count: 1,
                ..disabled()
            },
            cx,
        );
    });
    cx.run_until_parked();
    view.read_with(cx, |sheet, _| {
        assert_eq!(sheet.items().len(), 1);
        assert_eq!(sheet.items()[0].title, "second");
    });
}

#[gpui::test]
fn maintenance_honors_live_limits_and_runs_while_disabled(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&path).unwrap();
    let reader = DatabaseReader::open(&path).unwrap();
    let db = Connection::open(&path).unwrap();
    let save = |text: &str| {
        writer
            .save_clipboard_text(text, None, None)
            .unwrap()
            .unwrap()
    };
    let expired = save("expired on launch");
    db.execute(
        "UPDATE item SET createdAt = datetime('now', '-40 days') WHERE rowID = ?",
        [expired],
    )
    .unwrap();
    let (view, cx) = open(&dir, true, cx);
    assert!(reader.search_text(expired).unwrap().is_none());
    let older = save("older");
    let newest = save("newest");
    let shelf = save("idle");
    let deleted = writer.add_text("deleted", None).unwrap();
    db.execute(
        "UPDATE item SET zone='shelf', lastUsedAt=datetime('now','-2 days') WHERE rowID=?",
        [shelf],
    )
    .unwrap();
    db.execute(
        "UPDATE item SET deletedAt=datetime('now','-8 days') WHERE rowID=?",
        [deleted],
    )
    .unwrap();
    let mut policy = RegisteredPreferenceDefaults {
        clipboard_maximum_item_count: 1,
        shelf_idle_days: 0,
        recently_deleted_days: 7,
        ..disabled()
    };
    view.update(cx, |sheet, cx| sheet.apply_preferences(policy.clone(), cx));
    cx.run_until_parked();
    assert!(reader.search_text(older).unwrap().is_none());
    assert!(reader.search_text(newest).unwrap().is_some());
    assert!(reader.search_text(deleted).unwrap().is_none());
    assert!(reader.search_text(shelf).unwrap().is_some());

    policy.shelf_idle_days = 1;
    view.update(cx, |sheet, cx| sheet.apply_preferences(policy, cx));
    cx.run_until_parked();
    assert!(reader.search_text(shelf).unwrap().is_none());
    let idle = save("idle after launch");
    db.execute(
        "UPDATE item SET zone='shelf', lastUsedAt=datetime('now','-2 days') WHERE rowID=?",
        [idle],
    )
    .unwrap();
    save("more recent");
    cx.executor().advance_clock(Duration::from_secs(600));
    assert!(reader.search_text(newest).unwrap().is_none());
    assert!(reader.search_text(idle).unwrap().is_some());
    cx.executor()
        .advance_clock(Duration::from_secs(6 * 3600 - 600));
    assert!(reader.search_text(idle).unwrap().is_none());
}

#[test]
fn range_clear_compares_utc_and_epoch_dates_and_only_removes_whole_clipboard_entries() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&path).unwrap();
    let db = Connection::open(&path).unwrap();
    let since = "2026-01-02T00:00:00.125Z".parse::<DateTime<Utc>>().unwrap();
    let save = |name: &str, date: &dyn rusqlite::ToSql| {
        let id = writer
            .save_clipboard_text(name, None, None)
            .unwrap()
            .unwrap();
        db.execute(
            "UPDATE item SET createdAt = ? WHERE rowID = ?",
            params![date, id],
        )
        .unwrap();
        id
    };
    let old = save("old", &"2026-01-02 00:00:00.124");
    let old_offset = save("old offset", &"2026-01-02T02:00:00.124+02:00");
    let old_epoch = save("old epoch", &1767312000_i64);
    let unknown = save("unknown", &"invalid date");
    let exact = save("exact", &"2026-01-02 00:00:00.125");
    let epoch = save("epoch", &1767312000.125_f64);
    let next = save("later", &1767312001_i64);
    let deleted = save("deleted", &"2026-01-02 00:01:00.000");
    writer.mark_deleted(&[deleted]).unwrap();
    let pinned = save("pinned", &"2026-01-02 01:00:00.000");
    writer.pin(&[pinned]).unwrap();
    let shelf = save("shelf", &"2026-01-02 01:00:00.000");
    db.execute("UPDATE item SET zone = 'shelf' WHERE rowID = ?", [shelf])
        .unwrap();
    let child = save("child", &"2026-01-02 00:10:00.000");
    db.execute(
        "UPDATE item SET parentRowID = ? WHERE rowID = ?",
        [old, child],
    )
    .unwrap();
    let reader = DatabaseReader::open(&path).unwrap();
    assert_eq!(writer.clear_clipboard_history(Some(since)).unwrap(), 4);
    for id in [exact, epoch, next, deleted] {
        assert_eq!(reader.search_text(id).unwrap(), None, "{id}");
        assert!(reader.representations(id).unwrap().is_empty());
    }
    for id in [old, old_offset, old_epoch, unknown, child] {
        assert!(reader.search_text(id).unwrap().is_some(), "{id}");
    }
    assert_eq!(writer.clear_clipboard_history(None).unwrap(), 4);
    assert_eq!(reader.search_text(child).unwrap(), None);
    assert!(reader.search_text(pinned).unwrap().is_some());
    assert!(reader.search_text(shelf).unwrap().is_some());
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn native_color_survives_the_recorder_worker_retry_and_replay(cx: &mut TestAppContext) {
    use objc2_app_kit::{NSColor, NSPasteboardTypeColor};
    use objc2_foundation::NSKeyedArchiver;
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(&dir, true, cx);
    let path = dir.path().join("wdrop.sqlite");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TRIGGER fail_color BEFORE INSERT ON item BEGIN SELECT RAISE(ABORT, 'fixture'); END;").unwrap();
    let color = NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 0.0, 0.5, 1.0);
    // SAFETY: NSColor implements NSSecureCoding, and the constant is an AppKit pasteboard type.
    let format = unsafe {
        Representation {
            item_index: 0,
            type_id: NSPasteboardTypeColor.to_string(),
            data: NSKeyedArchiver::archivedDataWithRootObject_requiringSecureCoding_error(
                &color, true,
            )
            .unwrap()
            .to_vec(),
        }
    };
    let worker = view.update(cx, |sheet, cx| sheet.capture_worker(cx));
    worker
        .try_send(Command::Save(Capture {
            at: Utc::now(),
            snapshot: ClipboardSnapshot {
                formats: vec![format.clone()],
                file_paths: vec![],
                source_app: Some("test.palette".into()),
                source_app_name: Some("Palette".into()),
                allow_external_processing: true,
            },
        }))
        .unwrap();
    cx.run_until_parked();
    db.execute_batch("DROP TRIGGER fail_color").unwrap();
    view.update(cx, |sheet, cx| {
        assert!(sheet.pending_save_failure());
        sheet.pause(None, cx);
        sheet.retry_pending_saves();
    });
    cx.run_until_parked();
    view.read_with(cx, |sheet, _| {
        assert!(sheet.manually_paused() && !sheet.pending_save_failure())
    });
    let reader = DatabaseReader::open(&path).unwrap();
    let items = reader.recent_items("clipboard", 10).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].kind, "color");
    assert_eq!(items[0].title, "#FF0080");
    assert_eq!(items[0].source_app_name.as_deref(), Some("Palette"));
    assert_eq!(
        reader
            .clipboard_export(&items, false, dir.path())
            .unwrap()
            .formats,
        [format]
    );
}
