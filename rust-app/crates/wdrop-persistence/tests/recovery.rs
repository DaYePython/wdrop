use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use wdrop_domain::{StorageMode, Zone};
use wdrop_persistence::{DatabaseReader, DatabaseWriter, FileProgress};

fn files(dir: &Path) -> [PathBuf; 3] {
    ["A/Report.txt", "B/Report.txt", "C/Report.txt"].map(|name| dir.join(name))
}

#[test]
fn interrupted_move_recovers_each_original_even_when_hashes_are_shared() {
    if let Some(root) = std::env::var_os("WDROP_TEST_MOVE_STORE") {
        let root = PathBuf::from(root);
        let writer = DatabaseWriter::open(&root.join("store/wdrop.sqlite")).unwrap();
        let sources = files(&root);
        writer
            .file_lifecycle()
            .with_progress(&|progress| {
                if matches!(progress, FileProgress::Moved { completed: 3, .. }) {
                    assert!(sources.iter().all(|path| !path.exists()));
                    let guard = fs::File::open(root.join("store/.file-operations.lock")).unwrap();
                    assert!(matches!(
                        guard.try_lock(),
                        Err(fs::TryLockError::WouldBlock)
                    ));
                    std::process::exit(73);
                }
                true
            })
            .import_files(&sources, Zone::Shelf, StorageMode::Moved, None)
            .unwrap();
        panic!("child missed the precommit interruption");
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = root.join("store/wdrop.sqlite");
    let sources = files(root);
    let contents = ["unique", "shared", "shared"];
    for (path, data) in sources.iter().zip(contents) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
    let saved = DatabaseWriter::open(&db)
        .unwrap()
        .import_files(&sources[1..2], Zone::Library, StorageMode::Copy, None)
        .unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "interrupted_move_recovers_each_original_even_when_hashes_are_shared",
        ])
        .env("WDROP_TEST_MOVE_STORE", root)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(73));
    fs::write(&sources[1], "collision").unwrap();
    for _ in 0..2 {
        let writer = DatabaseWriter::open(&db).unwrap();
        writer.clean_storage(0, 30).unwrap();
        let reader = DatabaseReader::open(&db).unwrap();
        assert_eq!(reader.recent_items("library", 10).unwrap().len(), 1);
        assert_eq!(
            fs::read_to_string(&reader.file_paths(saved).unwrap()[0]).unwrap(),
            "shared"
        );
        assert_eq!(fs::read_to_string(&sources[0]).unwrap(), "unique");
        assert_eq!(fs::read_to_string(&sources[1]).unwrap(), "collision");
        assert_eq!(
            fs::read_to_string(root.join("B/Report 2.txt")).unwrap(),
            "shared"
        );
        assert_eq!(fs::read_to_string(&sources[2]).unwrap(), "shared");
        assert!(!root.join("B/Report 3.txt").exists());
    }
}

fn isolated_writer(db: &Path) -> DatabaseWriter {
    let trash = db.parent().unwrap().join("fixture-trash");
    fs::create_dir_all(&trash).unwrap();
    DatabaseWriter::open_with_trash(db, move |path| {
        let folder = trash.join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&folder)?;
        fs::rename(path, folder.join(path.file_name().unwrap()))
    })
    .unwrap()
}

#[test]
fn committed_stack_finishes_trash_once_and_put_back_is_atomic() {
    if let Some(root) = std::env::var_os("WDROP_TEST_COMMITTED_STORE") {
        let root = PathBuf::from(root);
        let writer = isolated_writer(&root.join("store/wdrop.sqlite"));
        writer
            .file_lifecycle()
            .with_progress(&|progress| {
                if progress == FileProgress::Committed {
                    std::process::exit(74);
                }
                true
            })
            .import_files(&files(&root), Zone::Shelf, StorageMode::Moved, None)
            .unwrap();
        panic!("child missed the postcommit interruption");
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = root.join("store/wdrop.sqlite");
    let sources = files(root);
    for (path, data) in sources.iter().zip(["unique", "shared", "shared"]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "committed_stack_finishes_trash_once_and_put_back_is_atomic",
        ])
        .env("WDROP_TEST_COMMITTED_STORE", root)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(74));
    drop(isolated_writer(&db));
    let writer = isolated_writer(&db);
    assert_eq!(
        fs::read_dir(root.join("store/fixture-trash"))
            .unwrap()
            .count(),
        1
    );
    assert!(sources.iter().all(|path| !path.exists()));
    let reader = DatabaseReader::open(&db).unwrap();
    let item = reader.recent_items("library", 1).unwrap().remove(0);
    let id = item.id.unwrap();
    let cancelled = writer
        .file_lifecycle()
        .with_progress(&|progress| !matches!(progress, FileProgress::Restored { completed: 1, .. }))
        .put_back(id);
    assert!(matches!(
        cancelled,
        Err(wdrop_persistence::PersistenceError::Cancelled)
    ));
    assert!(sources.iter().all(|path| !path.exists()));
    assert_eq!(reader.file_paths(item.row_id).unwrap().len(), 3);
    fs::remove_dir(root.join("A")).unwrap();
    fs::write(&sources[1], "keep").unwrap();
    let restored = writer.put_back(id).unwrap();
    assert_eq!(restored.len(), 3);
    assert_eq!(fs::read_to_string(&sources[1]).unwrap(), "keep");
    assert_eq!(restored[1].file_name().unwrap(), "Report 2.txt");
    for (path, data) in restored.iter().zip(["unique", "shared", "shared"]) {
        assert_eq!(fs::read_to_string(path).unwrap(), data);
    }
    assert!(reader.recent_items("library", 1).unwrap().is_empty());
    assert!(writer.put_back(id).is_err());
}

#[test]
fn killed_migration_retries_from_v18_with_a_readable_backup() {
    if let Some(db) = std::env::var_os("WDROP_TEST_MIGRATE") {
        DatabaseWriter::open(Path::new(&db)).unwrap();
        panic!("migration should be blocked by the fixture reader");
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wdrop.sqlite");
    let mut fixture = rusqlite::Connection::open(&path).unwrap();
    fixture
        .execute_batch("CREATE TABLE grdb_migrations (identifier TEXT NOT NULL PRIMARY KEY)")
        .unwrap();
    for section in include_str!("../src/migrations.sql")
        .split("-- v")
        .skip(1)
        .take(18)
    {
        let (version, sql) = section.split_once('\n').unwrap();
        let version = version.trim();
        fixture.execute_batch(sql).unwrap();
        fixture
            .execute(
                "INSERT INTO grdb_migrations VALUES (?)",
                [format!("v{version}")],
            )
            .unwrap();
    }
    fixture.execute_batch("INSERT INTO item (id,zone,storage,kind,title,searchText,isSensitive,isPreviewOnly,createdAt,lastUsedAt,useCount,syncVersion)
        VALUES (randomblob(16),'clipboard','copy','text','Saved','Saved',0,0,'2026-12-10 12:00:00.000','2026-12-10 12:00:00.000',0,0);
        INSERT INTO representation VALUES (1,0,0,'public.utf8-plain-text',CAST('Saved' AS BLOB));").unwrap();
    let backups = dir.path().join("backups");
    fs::create_dir(&backups).unwrap();
    fs::write(backups.join("wdrop-stale.sqlite.partial"), "interrupted").unwrap();
    let hold = fixture.transaction().unwrap();
    hold.query_row("SELECT count(*) FROM item", [], |_| Ok(()))
        .unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "killed_migration_retries_from_v18_with_a_readable_backup",
        ])
        .env("WDROP_TEST_MIGRATE", &path)
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
    let journal = dir.path().join("wdrop.sqlite-journal");
    while !journal.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(
        journal.exists(),
        "child never wrote the migration rollback journal"
    );
    drop(hold);
    drop(fixture);
    let snapshot = fs::read_dir(&backups)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|path| path.extension().is_some_and(|s| s == "sqlite"))
        .unwrap();
    let before = DatabaseReader::open(&snapshot).unwrap();
    assert_eq!(before.inspect().unwrap().applied_migrations.len(), 18);
    assert_eq!(before.representations(1).unwrap()[0].data, b"Saved");
    drop(before);
    for _ in 0..2 {
        DatabaseWriter::open(&path).unwrap();
        let after = DatabaseReader::open(&path).unwrap();
        assert_eq!(after.inspect().unwrap().applied_migrations.len(), 20);
        assert_eq!(after.representations(1).unwrap()[0].data, b"Saved");
    }
    assert!(!backups.join("wdrop-stale.sqlite.partial").exists());
}

#[cfg(unix)]
#[test]
fn pending_restore_recovery_ignores_dangling_and_redirected_symlinks() {
    use std::os::unix::fs::{MetadataExt, symlink};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = root.join("store/wdrop.sqlite");
    let source = root.join("Report.txt");
    fs::write(&source, "moved-payload").unwrap();

    let writer = isolated_writer(&db);
    writer
        .import_files(&[source.clone()], Zone::Library, StorageMode::Moved, None)
        .unwrap();
    let reader = DatabaseReader::open(&db).unwrap();
    let id = reader.recent_items("library", 1).unwrap()[0].id.unwrap();
    drop(writer);

    let pending = root.join("store/blobs/.pending-moves");
    fs::create_dir_all(&pending).unwrap();

    // Case 1: target path is occupied by a dangling symlink.
    symlink(root.join("missing-target"), &source).unwrap();
    fs::write(
        pending.join("dangling.restore"),
        serde_json::json!({
            "item": id,
            "path": source,
            "inode": 424242u64,
        })
        .to_string(),
    )
    .unwrap();
    drop(isolated_writer(&db));
    assert!(source.symlink_metadata().is_ok());
    assert!(!pending.join("dangling.restore").exists());
    fs::remove_file(&source).unwrap();

    // Case 2: target path is a symlink pointing to another file whose inode matches the marker.
    let target = root.join("keep-target.txt");
    fs::write(&target, "important").unwrap();
    let target_inode = fs::metadata(&target).unwrap().ino();
    symlink(&target, &source).unwrap();
    fs::write(
        pending.join("redirected.restore"),
        serde_json::json!({
            "item": id,
            "path": source,
            "inode": target_inode,
        })
        .to_string(),
    )
    .unwrap();
    drop(isolated_writer(&db));
    assert!(source.symlink_metadata().is_ok());
    assert_eq!(fs::read_to_string(&target).unwrap(), "important");
    assert_eq!(
        fs::read_dir(root.join("store/fixture-trash"))
            .unwrap()
            .count(),
        0
    );
    fs::remove_file(&source).unwrap();

    // Case 3: an actual partially restored file with the recorded inode is trashed once.
    fs::write(&source, "staged-restore").unwrap();
    let staged_inode = fs::symlink_metadata(&source).unwrap().ino();
    fs::write(
        pending.join("matching.restore"),
        serde_json::json!({
            "item": id,
            "path": source,
            "inode": staged_inode,
        })
        .to_string(),
    )
    .unwrap();
    drop(isolated_writer(&db));
    assert!(source.symlink_metadata().is_err());
    assert_eq!(
        fs::read_dir(root.join("store/fixture-trash"))
            .unwrap()
            .count(),
        1
    );
}
