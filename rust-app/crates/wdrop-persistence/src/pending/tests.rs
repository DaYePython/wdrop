use super::*;
use crate::{DatabaseReader, DatabaseWriter};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use tempfile::tempdir;

#[cfg(windows)]
#[test]
fn file_paths_preserve_unpaired_utf16_surrogates() {
    use std::os::windows::ffi::OsStringExt;

    let path = std::path::PathBuf::from(std::ffi::OsString::from_wide(&[
        b'C' as u16,
        b':' as u16,
        b'\\' as u16,
        0xd800,
    ]));
    let encoded = crate::filesystem::pending::encode_file_path(&path);
    let decoded = crate::filesystem::pending::decode_file_path(&encoded, Some("windows-utf16le"));

    assert_eq!(decoded, path);
}

#[test]
fn pending_paths_accept_legacy_and_known_encodings_only() {
    use crate::filesystem::pending::{decode_file_path, valid_file_paths};
    let legacy = "旧记录/示例".as_bytes();
    assert_eq!(
        decode_file_path(legacy, None),
        std::path::Path::new("旧记录/示例")
    );
    assert!(valid_file_paths(&[legacy.to_vec()], None));
    assert!(valid_file_paths(&[legacy.to_vec()], Some("unix-bytes")));
    assert!(valid_file_paths(&[legacy.to_vec()], Some("utf8")));
    assert!(!valid_file_paths(&[vec![1]], Some("windows-utf16le")));
    assert!(!valid_file_paths(&[], Some("unknown")));
}

impl PendingClipboardStore {
    // These fixtures stage a single plain-text format or file references.
    fn persist(
        &self,
        capture: &PendingClipboardCapture,
        order: u64,
    ) -> Result<Option<store::Record>, PersistenceError> {
        let content = Entry::new(&capture.formats).map(|entry| CapturedContent::take(entry).0);
        self.persist_prepared(capture, content.as_ref(), order)
            .map(Some)
    }
}

fn capture(text: &str, captured_at: DateTime<Utc>) -> PendingClipboardCapture {
    PendingClipboardCapture {
        capture_id: Uuid::new_v4(),
        captured_at,
        formats: vec![Representation::plain_text(text)],
        file_paths: Vec::new(),
        source_app: Some("com.example.editor".into()),
        source_app_name: Some("Editor".into()),
        allow_external_processing: true,
    }
}

#[test]
fn external_processing_opt_out_survives_pending_capture_restart() {
    let root = tempdir().unwrap();
    let mut original = capture("keep only in local history", Utc::now());
    original.allow_external_processing = false;
    let store = PendingClipboardStore::lock(root.path()).unwrap();
    let record = store.persist(&original, 1).unwrap().unwrap();
    assert!(
        !store
            .read(&record)
            .unwrap()
            .capture
            .allow_external_processing
    );
    drop(store);

    let restarted = PendingClipboardStore::lock(root.path()).unwrap();
    let record = restarted.records().unwrap().pop().unwrap();
    assert!(
        !restarted
            .read(&record)
            .unwrap()
            .capture
            .allow_external_processing
    );
}

#[test]
fn legacy_pending_manifest_defaults_to_external_processing_allowed() {
    let root = tempdir().unwrap();
    let store = PendingClipboardStore::lock(root.path()).unwrap();
    let capture = capture("legacy pending text", Utc::now());
    store.persist(&capture, 1).unwrap();
    let manifest = store.pending_path(capture.capture_id).join("manifest.json");
    let mut value: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    value
        .as_object_mut()
        .unwrap()
        .remove("allow_external_processing");
    fs::write(&manifest, serde_json::to_vec(&value).unwrap()).unwrap();

    let migrated = store.records().unwrap().pop().unwrap();
    let capture = store.read(&migrated).unwrap().capture;
    assert!(capture.allow_external_processing);
}

#[test]
fn expired_sensitive_spool_is_removed_before_retry_even_if_database_writes_fail() {
    let root = tempdir().unwrap();
    let path = root.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&path).unwrap();
    let store = PendingClipboardStore::lock(root.path()).unwrap();
    let now = Utc::now();
    let first = capture("unavailable", now);
    let sensitive = capture("4111 1111 1111 1111", now - chrono::Duration::hours(25));
    store.persist(&first, 1).unwrap();
    store.persist(&sensitive, 2).unwrap();
    drop(store);
    writer.connection.execute_batch("CREATE TRIGGER fail_capture BEFORE INSERT ON item BEGIN SELECT RAISE(ABORT, 'blocked'); END").unwrap();
    let queue = ClipboardQueue::new(AppPaths {
        root: root.path().to_owned(),
    });
    assert!(queue.flush(&Default::default(), now).is_err());
    let store = PendingClipboardStore::lock(root.path()).unwrap();
    assert!(!store.pending_path(sensitive.capture_id).exists());
    assert!(store.pending_path(first.capture_id).exists());
    drop(store);
    writer.clear_clipboard_history(None).unwrap();
    writer
        .connection
        .execute_batch("DROP TRIGGER fail_capture")
        .unwrap();
    queue.flush(&Default::default(), now).unwrap();
    assert!(
        DatabaseReader::open(&path)
            .unwrap()
            .recent_items("clipboard", 10)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn disk_failure_retains_one_copy_until_retry_expiry_or_clear() {
    let root = tempdir().unwrap();
    let path = root.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&path).unwrap();
    let queue = ClipboardQueue::new(AppPaths {
        root: root.path().to_owned(),
    });
    let now = Utc::now();
    let directory = root.path().join("clipboard-pending");
    for text in ["retry", "clear", "expire"] {
        if directory.exists() {
            fs::remove_dir(&directory).unwrap();
        }
        fs::write(&directory, b"blocked").unwrap();
        queue.enqueue(capture(text, now)).unwrap();
        assert!(queue.flush(&Default::default(), now).is_err());
        assert!(queue.enqueue(capture("later", now)).is_err());
        fs::remove_file(&directory).unwrap();
        if text == "clear" {
            writer.clear_clipboard_history(Some(now)).unwrap();
        }
        if text == "expire" {
            queue
                .prune(&Default::default(), now + chrono::Duration::days(31))
                .unwrap();
        }
        queue.flush(&Default::default(), now).unwrap();
        let rows = DatabaseReader::open(&path)
            .unwrap()
            .recent_items("clipboard", 10)
            .unwrap();
        if text == "retry" {
            assert_eq!(rows[0].title, "retry");
        } else {
            assert!(rows.is_empty());
        }
    }
}

#[test]
fn committed_formats_are_private_and_retry_preserves_submillisecond_precision() {
    let root = tempdir().unwrap();
    let store = PendingClipboardStore::lock(root.path()).unwrap();
    let mut original = capture(
        "identical",
        DateTime::from_timestamp(1_800_000_000, 123_456_789).unwrap(),
    );
    let record = store.persist(&original, 1).unwrap().unwrap();
    store.persist(&original, 2).unwrap();
    assert_eq!(store.records().unwrap().len(), 1);
    assert_eq!(store.read(&record).unwrap().capture, original);
    #[cfg(unix)]
    {
        let path = store.pending_path(original.capture_id);
        for directory in [path.parent().unwrap(), path.as_path()] {
            assert_eq!(
                fs::metadata(directory).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        for file in fs::read_dir(path).unwrap() {
            assert_eq!(
                file.unwrap().metadata().unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
    original.source_app = None;
    assert!(store.persist(&original, 2).is_err());
}

#[test]
fn corrupt_manifest_blocks_ranged_clear_but_full_clear_removes_all_queue_files() {
    let root = tempdir().unwrap();
    let paths = AppPaths {
        root: root.path().to_owned(),
    };
    let writer = DatabaseWriter::open(&paths.database()).unwrap();
    let reader = DatabaseReader::open(&paths.database()).unwrap();
    let pinned = writer
        .save_clipboard_text("keep", None, None)
        .unwrap()
        .unwrap();
    writer.pin(&[pinned]).unwrap();
    writer.save_clipboard_text("clear", None, None).unwrap();
    let queue = ClipboardQueue::new(paths.clone());
    let pending = paths.clipboard_pending();
    fs::create_dir_all(pending.join(".interrupted.writing")).unwrap();
    fs::create_dir(pending.join("broken.pending")).unwrap();
    fs::write(pending.join("broken.pending/manifest.json"), b"bad").unwrap();
    assert!(queue.flush(&Default::default(), Utc::now()).is_err());
    assert!(
        writer
            .clear_clipboard_history(Some(Utc::now() - chrono::Duration::hours(1)))
            .is_err()
    );
    assert!(pending.join("broken.pending").exists());
    assert_eq!(reader.recent_items("clipboard", 10).unwrap().len(), 1);
    assert_eq!(writer.clear_clipboard_history(None).unwrap(), 1);
    queue.flush(&Default::default(), Utc::now()).unwrap();
    assert_eq!(fs::read_dir(pending).unwrap().count(), 0);
    assert!(reader.recent_items("clipboard", 10).unwrap().is_empty());
    assert_eq!(
        reader.recent_items("library", 10).unwrap()[0].row_id,
        pinned
    );
}

#[test]
fn ranged_clear_keeps_receipts_for_older_deduplicated_copies() {
    let root = tempdir().unwrap();
    let paths = AppPaths {
        root: root.path().to_owned(),
    };
    let writer = DatabaseWriter::open(&paths.database()).unwrap();
    let reader = DatabaseReader::open(&paths.database()).unwrap();
    let now = Utc::now();
    let past = now - chrono::Duration::hours(2);
    let older = capture("refresh", past);
    let newer = capture("newer", now);
    let before = capture("keep", past);
    let store = PendingClipboardStore::lock(root.path()).unwrap();
    let record = store.persist(&older, 1).unwrap().unwrap();
    store.persist(&before, 2).unwrap();
    store.persist(&newer, 3).unwrap();
    writer
        .save_clipboard_text("refresh", Some("newer.app"), None)
        .unwrap();
    writer
        .save_pending_clipboard_capture(store.read(&record).unwrap())
        .unwrap();
    assert_eq!(
        reader.recent_items("clipboard", 1).unwrap()[0]
            .source_app
            .as_deref(),
        Some("newer.app")
    );
    drop(store);
    writer.clear_clipboard_history(Some(now)).unwrap();
    let queue = ClipboardQueue::new(paths.clone());
    queue.flush(&Default::default(), now).unwrap();
    let rows = reader.recent_items("clipboard", 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "keep");
}

#[test]
fn process_exit_after_commit_cannot_replay_a_deduplicated_then_pinned_copy() {
    const FIXTURE: &str = "WDROP_COMMITTED_FIXTURE";
    if let Some(root) = std::env::var_os(FIXTURE) {
        let paths = AppPaths { root: root.into() };
        let writer = DatabaseWriter::open(&paths.database()).unwrap();
        let original = writer
            .save_clipboard_text("same content", None, None)
            .unwrap()
            .unwrap();
        let copy = capture("same content", Utc::now());
        let store = PendingClipboardStore::lock(&paths.root).unwrap();
        let record = store.persist(&copy, 1).unwrap().unwrap();
        writer
            .save_pending_clipboard_capture(store.read(&record).unwrap())
            .unwrap();
        writer.pin(&[original]).unwrap();
        std::process::exit(0);
    }
    let dir = tempdir().unwrap();
    let paths = AppPaths {
        root: dir.path().to_owned(),
    };
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg(std::thread::current().name().unwrap())
        .env(FIXTURE, &paths.root)
        .status()
        .unwrap();
    assert!(status.success());
    let db = rusqlite::Connection::open(paths.database()).unwrap();
    let receipts = || {
        db.query_row("SELECT count(*) FROM clipboardSaveReceipt", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap()
    };
    assert_eq!(receipts(), 1);
    let queue = ClipboardQueue::new(paths.clone());
    queue.flush(&Default::default(), Utc::now()).unwrap();
    assert_eq!(receipts(), 0);
    let reader = DatabaseReader::open(&paths.database()).unwrap();
    assert!(reader.recent_items("clipboard", 10).unwrap().is_empty());
    assert_eq!(reader.recent_items("library", 10).unwrap().len(), 1);
    assert_eq!(fs::read_dir(paths.clipboard_pending()).unwrap().count(), 0);
}

#[test]
fn a_committed_copy_with_missing_payload_does_not_block_the_next_copy() {
    let dir = tempdir().unwrap();
    let paths = AppPaths {
        root: dir.path().to_owned(),
    };
    let db = DatabaseWriter::open(&paths.database()).unwrap();
    let store = PendingClipboardStore::lock(&paths.root).unwrap();
    let now = Utc::now();
    let first = capture("already saved", now);
    let record = store.persist(&first, 0).unwrap().unwrap();
    db.save_pending_clipboard_capture(store.read(&record).unwrap())
        .unwrap();
    fs::remove_file(store.pending_path(first.capture_id).join("0.data")).unwrap();
    let next = capture("still pending", now);
    store.persist(&next, 1).unwrap();
    drop(store);

    let queue = ClipboardQueue::new(paths.clone());
    queue.flush(&Default::default(), now).unwrap();
    let rows = DatabaseReader::open(&paths.database())
        .unwrap()
        .recent_items("clipboard", 10)
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].id, Some(next.capture_id));
    assert_eq!(rows[1].id, Some(first.capture_id));
    assert_eq!(fs::read_dir(paths.clipboard_pending()).unwrap().count(), 0);
}

#[test]
fn older_file_stack_preserves_newer_source_and_replays_members_in_order() {
    let dir = tempdir().unwrap();
    let paths = AppPaths {
        root: dir.path().to_owned(),
    };
    let writer = DatabaseWriter::open(&paths.database()).unwrap();
    let reader = DatabaseReader::open(&paths.database()).unwrap();
    let now = Utc::now();
    let files = ["two.txt", "一.txt"].map(|name| dir.path().join(name));
    for file in &files {
        fs::write(file, b"fixture").unwrap();
    }
    let original = writer
        .save_clipboard_files(&files, Some("newer.app"), None)
        .unwrap();
    let store = PendingClipboardStore::lock(dir.path()).unwrap();
    let mut copy = capture("", now - chrono::Duration::hours(1));
    copy.formats.clear();
    copy.file_paths = files.to_vec();
    store.persist(&copy, 1).unwrap();
    copy.capture_id = Uuid::new_v4();
    copy.file_paths.reverse();
    store.persist(&copy, 2).unwrap();
    drop(store);
    ClipboardQueue::new(paths)
        .flush(&Default::default(), now)
        .unwrap();
    let rows = reader.recent_items("clipboard", 10).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].row_id, original);
    assert_eq!(rows[0].source_app.as_deref(), Some("newer.app"));
    assert_eq!(rows[1].id, Some(copy.capture_id));
    let members = reader.stack_members(rows[1].row_id).unwrap();
    assert_eq!(
        members
            .iter()
            .map(|row| row.title.as_str())
            .collect::<Vec<_>>(),
        ["一.txt", "two.txt"]
    );
    writer.clear_clipboard_history(None).unwrap();
    for file in &files {
        assert_eq!(fs::read(file).unwrap(), b"fixture");
    }
}

#[test]
#[cfg(target_os = "macos")]
fn recovery_uses_the_bookmark_from_before_a_file_was_renamed() {
    let dir = tempdir().unwrap();
    let paths = AppPaths {
        root: dir.path().join("store"),
    };
    let source = dir.path().join("original.txt");
    let renamed = dir.path().join("renamed.txt");
    fs::write(&source, "reference only").unwrap();
    let mut copy = capture("", Utc::now());
    copy.formats.clear();
    copy.file_paths = vec![source.clone()];
    let store = PendingClipboardStore::lock(&paths.root).unwrap();
    let record = store.persist(&copy, 1).unwrap().unwrap();
    let bookmark = store
        .read(&record)
        .unwrap()
        .files
        .remove(0)
        .bookmark
        .unwrap();
    drop(store);
    fs::rename(&source, &renamed).unwrap();
    ClipboardQueue::new(paths.clone())
        .flush(&Default::default(), Utc::now())
        .unwrap();
    let reader = DatabaseReader::open(&paths.database()).unwrap();
    let row = reader.recent_items("clipboard", 1).unwrap().remove(0);
    assert_eq!(row.title, "original.txt");
    assert_eq!(
        reader.file_paths(row.row_id).unwrap()[0]
            .canonicalize()
            .unwrap(),
        renamed.canonicalize().unwrap()
    );
    fs::write(&source, "different file").unwrap();
    // Foundation may resolve a stale bookmark to a replacement at its old path.
    // Match FileBookmark.resolve and preserve the original data for future lookups.
    let saved: Vec<u8> = reader
        .connection
        .query_row(
            "SELECT bookmark FROM item WHERE rowID = ?",
            [row.row_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(saved, bookmark);
    assert_eq!(
        reader.file_paths(row.row_id).unwrap(),
        [crate::content::resolve_reference(Some(&bookmark), None).unwrap()]
    );
}

#[test]
fn concurrent_clear_and_recovery_never_resurrect_history() {
    let root = tempdir().unwrap();
    let paths = AppPaths {
        root: root.path().to_owned(),
    };
    let writer = DatabaseWriter::open(&paths.database()).unwrap();
    let queue = ClipboardQueue::new(paths.clone());
    let now = Utc::now();
    let store = PendingClipboardStore::lock(root.path()).unwrap();
    for order in 0..8 {
        store
            .persist(&capture(&format!("copy {order}"), now), order)
            .unwrap();
    }
    queue.enqueue(capture("about to be written", now)).unwrap();
    let replay = std::thread::spawn(move || queue.flush(&Default::default(), now));
    let clear = std::thread::spawn(move || writer.clear_clipboard_history(None));
    drop(store);
    clear.join().unwrap().unwrap();
    replay.join().unwrap().unwrap();
    ClipboardQueue::new(paths.clone())
        .flush(&Default::default(), now)
        .unwrap();
    assert!(
        DatabaseReader::open(&paths.database())
            .unwrap()
            .recent_items("clipboard", 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(fs::read_dir(paths.clipboard_pending()).unwrap().count(), 0);
}

#[test]
fn range_clear_uses_the_same_millisecond_for_database_disk_and_memory() {
    let dir = tempdir().unwrap();
    let paths = AppPaths {
        root: dir.path().to_owned(),
    };
    let writer = DatabaseWriter::open(&paths.database()).unwrap();
    let since = DateTime::from_timestamp(1_800_000_000, 125_999_999).unwrap();
    let at = DateTime::from_timestamp(1_800_000_000, 125_000_000).unwrap();
    let queue = ClipboardQueue::new(paths.clone());
    queue.enqueue(capture("memory", at)).unwrap();
    let store = PendingClipboardStore::lock(dir.path()).unwrap();
    store.persist(&capture("spooled", at), 0).unwrap();
    drop(store);
    for (title, value) in [
        ("epoch", rusqlite::types::Value::Real(1_800_000_000.125)),
        (
            "keep",
            rusqlite::types::Value::Text("2027-01-15T10:00:00.124+02:00".into()),
        ),
    ] {
        let id = writer
            .save_clipboard_text(title, None, None)
            .unwrap()
            .unwrap();
        writer
            .connection
            .execute(
                "UPDATE item SET createdAt=? WHERE rowID=?",
                rusqlite::params![value, id],
            )
            .unwrap();
    }
    assert_eq!(writer.clear_clipboard_history(Some(since)).unwrap(), 1);
    let reader = DatabaseReader::open(&paths.database()).unwrap();
    assert_eq!(
        reader.recent_items("clipboard", 10).unwrap()[0].title,
        "keep"
    );
    queue.flush(&Default::default(), since).unwrap();
    let rows = reader.recent_items("clipboard", 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "keep");
}

#[test]
fn replay_respects_newer_numeric_dates_and_the_retention_boundary() {
    let dir = tempdir().unwrap();
    let paths = AppPaths {
        root: dir.path().to_owned(),
    };
    let writer = DatabaseWriter::open(&paths.database()).unwrap();
    let at = DateTime::from_timestamp(1_800_000_000, 125_000_000).unwrap();
    let now = at + chrono::Duration::days(30) + chrono::Duration::microseconds(900);
    let reader = DatabaseReader::open(&paths.database()).unwrap();
    let queue = ClipboardQueue::new(paths);
    let id = writer
        .save_clipboard_text("duplicate", Some("newer.app"), None)
        .unwrap()
        .unwrap();
    writer
        .connection
        .execute(
            "UPDATE item SET createdAt = 1800000010.125 WHERE rowID = ?",
            [id],
        )
        .unwrap();
    queue
        .enqueue(capture("duplicate", at + chrono::Duration::seconds(1)))
        .unwrap();
    queue.flush(&Default::default(), now).unwrap();
    let rows = reader.recent_items("clipboard", 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].source_app.as_deref(), Some("newer.app"));
    for (title, time) in [
        ("retain", at),
        ("expired", at - chrono::Duration::milliseconds(1)),
    ] {
        queue.enqueue(capture(title, time)).unwrap();
        queue.flush(&Default::default(), now).unwrap();
    }
    let rows = reader.recent_items("clipboard", 10).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().any(|row| row.title == "retain"));
}

#[test]
fn failed_clear_or_receipt_insert_keeps_the_pending_copy_recoverable() {
    let dir = tempdir().unwrap();
    let paths = AppPaths {
        root: dir.path().to_owned(),
    };
    let writer = DatabaseWriter::open(&paths.database()).unwrap();
    let now = Utc::now();
    let queue = ClipboardQueue::new(paths.clone());
    writer
        .save_clipboard_text("already saved", None, None)
        .unwrap();
    writer.connection.execute_batch("CREATE TRIGGER reject_receipt BEFORE INSERT ON clipboardSaveReceipt BEGIN SELECT RAISE(ABORT,'blocked'); END;
        CREATE TRIGGER reject_clear BEFORE DELETE ON item BEGIN SELECT RAISE(ABORT,'blocked'); END;").unwrap();
    queue.enqueue(capture("retry", now)).unwrap();
    assert!(queue.flush(&Default::default(), now).is_err());
    assert!(writer.clear_clipboard_history(None).is_err());
    let reader = DatabaseReader::open(&paths.database()).unwrap();
    assert_eq!(reader.recent_items("clipboard", 10).unwrap().len(), 1);
    writer
        .connection
        .execute_batch("DROP TRIGGER reject_receipt; DROP TRIGGER reject_clear;")
        .unwrap();
    queue.flush(&Default::default(), now).unwrap();
    assert_eq!(reader.recent_items("clipboard", 10).unwrap().len(), 2);
}
