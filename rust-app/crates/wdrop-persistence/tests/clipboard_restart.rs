use chrono::{DateTime, Utc};
use rusqlite::Connection;
use std::{fs, path::PathBuf, process::Command};
use uuid::Uuid;
use wdrop_domain::RegisteredPreferenceDefaults;
use wdrop_persistence::{
    AppPaths, ClipboardQueue, DatabaseReader, DatabaseWriter, PendingClipboardCapture,
    Representation,
};

const STORE_ROOT: &str = "WDROP_PENDING_RESTART_TEST_ROOT";

fn capture() -> PendingClipboardCapture {
    PendingClipboardCapture {
        capture_id: Uuid::from_u128(0x35c7_174b_4cdf_4b92_9b12_328a_3b3a_0761),
        captured_at: DateTime::<Utc>::from_timestamp_millis(1_800_000_000_123).unwrap(),
        formats: vec![
            Representation {
                item_index: 0,
                type_id: "public.html".into(),
                data: b"<b>restart</b>".to_vec(),
            },
            Representation::plain_text("saved across process restart"),
            Representation {
                item_index: 1,
                type_id: "public.png".into(),
                data: vec![0, 1, 255, 0],
            },
        ],
        file_paths: Vec::new(),
        source_app: Some("com.example.restart-test".into()),
        source_app_name: Some("Restart test".into()),
        allow_external_processing: true,
    }
}

#[test]
fn restart_after_rejected_write_recovers_original_formats_once() {
    if let Some(root) = std::env::var_os(STORE_ROOT) {
        let paths = AppPaths {
            root: PathBuf::from(root),
        };
        let queue = ClipboardQueue::new(paths.clone());
        queue.enqueue(capture()).unwrap();
        assert!(
            queue
                .flush(&Default::default(), capture().captured_at)
                .is_err()
        );
        std::process::exit(0);
    }
    let directory = tempfile::tempdir().unwrap();
    let paths = AppPaths {
        root: directory.path().join("store"),
    };
    DatabaseWriter::open(&paths.database()).unwrap();
    let db = Connection::open(paths.database()).unwrap();
    db.execute_batch("CREATE TRIGGER reject_insert BEFORE INSERT ON item BEGIN SELECT RAISE(ABORT,'fixture'); END").unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("restart_after_rejected_write_recovers_original_formats_once")
        .env(STORE_ROOT, &paths.root)
        .status()
        .unwrap();
    assert!(status.success());
    let reader = DatabaseReader::open(&paths.database()).unwrap();
    assert!(reader.recent_items("clipboard", 10).unwrap().is_empty());
    assert_eq!(fs::read_dir(paths.clipboard_pending()).unwrap().count(), 1);
    db.execute_batch("DROP TRIGGER reject_insert").unwrap();
    let policy = RegisteredPreferenceDefaults::default();
    for _ in 0..2 {
        ClipboardQueue::new(paths.clone())
            .flush(&policy, capture().captured_at)
            .unwrap();
    }
    let rows = reader.recent_items("clipboard", 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "saved across process restart");
    assert_eq!(rows[0].created_at, "2027-01-15 08:00:00.123");
    assert_eq!(rows[0].source_app, capture().source_app);
    assert_eq!(
        reader.representations(rows[0].row_id).unwrap(),
        capture().formats
    );
    assert_eq!(fs::read_dir(paths.clipboard_pending()).unwrap().count(), 0);
    assert_eq!(
        db.query_row("SELECT count(*) FROM clipboardSaveReceipt", [], |row| row
            .get::<_, i64>(
            0
        ))
        .unwrap(),
        0
    );
}
