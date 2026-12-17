use std::fs;
use wdrop_persistence::DatabaseWriter;

#[test]
fn unfinished_set_aside_is_completed_before_sqlite_opens() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = root.join("wdrop.sqlite");
    fs::create_dir_all(root.join("SetAside/backup")).unwrap();
    fs::write(root.join("SetAside/.in-progress"), "backup").unwrap();
    fs::write(root.join("SetAside/backup/wdrop.sqlite"), b"previous").unwrap();
    fs::write(&db, b"interrupted").unwrap();
    fs::create_dir(root.join("blobs")).unwrap();
    fs::write(root.join("blobs/only-copy"), b"keep").unwrap();
    DatabaseWriter::open(&db).unwrap();
    DatabaseWriter::open(&db).unwrap();
    assert_eq!(
        fs::read(root.join("SetAside/backup/wdrop.sqlite")).unwrap(),
        b"previous"
    );
    assert_eq!(
        fs::read(root.join("SetAside/backup/wdrop 2.sqlite")).unwrap(),
        b"interrupted"
    );
    assert_eq!(
        fs::read(root.join("SetAside/backup/blobs/only-copy")).unwrap(),
        b"keep"
    );
    assert!(!root.join("SetAside/.in-progress").exists());
}

#[test]
fn invalid_or_busy_set_aside_keeps_the_marker_and_database() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&db).unwrap();
    writer.add_text("keep me", None).unwrap();
    let marker = dir.path().join("SetAside/.in-progress");
    fs::create_dir(marker.parent().unwrap()).unwrap();
    fs::write(&marker, "backup").unwrap();
    assert!(DatabaseWriter::open(&db).is_err());
    assert!(db.exists() && marker.exists());
    drop(writer);
    for name in ["", "..", "../outside", "nested/folder"] {
        fs::write(&marker, name).unwrap();
        assert!(DatabaseWriter::open(&db).is_err());
        assert_eq!(fs::read_to_string(&marker).unwrap(), name);
        assert!(db.exists());
    }
}

#[test]
fn swift_pending_move_restores_once_with_a_numbered_name_and_keeps_committed_blobs() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    let db = store.join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&db).unwrap();
    let file = dir.path().join("Report.txt");
    fs::write(&file, "only copy").unwrap();
    let row = writer
        .import_files(
            std::slice::from_ref(&file),
            wdrop_domain::Zone::Library,
            wdrop_domain::StorageMode::Copy,
            None,
        )
        .unwrap();
    drop(writer);
    let pending = store.join("blobs/.pending-moves");
    fs::create_dir_all(&pending).unwrap();
    let connection = rusqlite::Connection::open(&db).unwrap();
    let hash: String = connection
        .query_row("SELECT blobHash FROM item WHERE rowID=?", [row], |r| {
            r.get(0)
        })
        .unwrap();
    let marker = pending.join(&hash);
    let blob = store.join("blobs").join(&hash[..2]).join(&hash);
    fs::write(&marker, file.to_str().unwrap()).unwrap();
    DatabaseWriter::open(&db).unwrap();
    assert!(blob.exists() && !marker.exists());
    connection
        .execute("DELETE FROM item WHERE rowID=?", [row])
        .unwrap();
    fs::write(&file, "new owner").unwrap();
    fs::write(&marker, file.to_str().unwrap()).unwrap();
    DatabaseWriter::open(&db).unwrap();
    DatabaseWriter::open(&db)
        .unwrap()
        .clean_storage(0, 30)
        .unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "new owner");
    assert_eq!(
        fs::read_to_string(dir.path().join("Report 2.txt")).unwrap(),
        "only copy"
    );
    assert!(!blob.exists() && !marker.exists() && !dir.path().join("Report 3.txt").exists());
}

#[test]
fn writable_operations_share_the_relaunch_lock_but_readers_create_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&db).unwrap();
    let lock = dir.path().join(".file-operations.lock");
    let relaunch = fs::File::open(&lock).unwrap();
    let first = writer.file_operation_guard().unwrap();
    let second = wdrop_persistence::FileOperationGuard::acquire(dir.path()).unwrap();
    assert!(matches!(
        relaunch.try_lock(),
        Err(fs::TryLockError::WouldBlock)
    ));
    drop(first);
    assert!(matches!(
        relaunch.try_lock(),
        Err(fs::TryLockError::WouldBlock)
    ));
    drop(second);
    relaunch.try_lock().unwrap();
    drop(relaunch);
    drop(writer);
    fs::remove_file(&lock).unwrap();
    wdrop_persistence::DatabaseReader::open(&db).unwrap();
    assert!(!lock.exists());
}

use wdrop_domain::{ReferenceHealth, StorageMode, Zone};
use wdrop_persistence::{DatabaseReader, FileProgress, PersistenceError};

#[test]
fn relocating_and_converting_a_stack_preserves_member_identity_and_user_titles() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store/wdrop.sqlite");
    let writer = DatabaseWriter::open(&db).unwrap();
    let paths = ["one.txt", "two.txt"].map(|name| dir.path().join(name));
    for path in &paths {
        fs::write(path, path.to_str().unwrap()).unwrap();
    }
    let row = writer
        .import_files(&paths, Zone::Shelf, StorageMode::Reference, None)
        .unwrap();
    let reader = DatabaseReader::open(&db).unwrap();
    let parent = reader.recent_items("shelf", 1).unwrap()[0].id.unwrap();
    let member = reader.stack_members(row).unwrap()[0].clone();
    let id = member.id.unwrap();
    let renamed = dir.path().join("new-name.txt");
    fs::rename(&paths[0], &renamed).unwrap();
    #[cfg(target_os = "macos")]
    {
        assert_eq!(
            writer.check_reference_health(parent).unwrap(),
            ReferenceHealth::Ok
        );
        assert_eq!(reader.stack_members(row).unwrap()[0].title, "new-name.txt");
    }
    fs::remove_file(&renamed).unwrap();
    assert_eq!(
        writer.check_reference_health(parent).unwrap(),
        ReferenceHealth::Missing
    );
    let replacement = dir.path().join("replacement.txt");
    fs::write(&replacement, "new content").unwrap();
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "UPDATE item SET title='Custom', isRenamed=1 WHERE rowID=?",
            [member.row_id],
        )
        .unwrap();
    writer.relocate_reference(id, &replacement).unwrap();
    assert_eq!(
        writer.check_reference_health(parent).unwrap(),
        ReferenceHealth::Ok
    );
    assert_eq!(reader.stack_members(row).unwrap()[0].title, "Custom");
    assert_eq!(
        reader.file_paths(row).unwrap()[0],
        replacement.canonicalize().unwrap()
    );
    assert!(
        reader
            .search_text(row)
            .unwrap()
            .unwrap()
            .contains("replacement.txt")
    );
    let cancelled = writer
        .file_lifecycle()
        .with_progress(&|event| !matches!(event, FileProgress::Moved { completed: 1, .. }))
        .move_into_library(parent);
    assert!(matches!(cancelled, Err(PersistenceError::Cancelled)));
    assert!(replacement.exists() && paths[1].exists());
    writer.file_lifecycle().move_into_library(parent).unwrap();
    assert!(!replacement.exists() && !paths[1].exists());
    assert_eq!(
        reader.recent_items("library", 1).unwrap()[0].id,
        Some(parent)
    );
    assert_eq!(reader.stack_members(row).unwrap()[0].id, Some(id));
    assert_eq!(writer.put_back(parent).unwrap().len(), 2);
    assert_eq!(fs::read_to_string(replacement).unwrap(), "new content");
}

#[test]
fn reopening_and_cleaning_during_an_import_preserves_active_work_then_recovers_leftovers() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("store");
    let path = root.join("wdrop.sqlite");
    let source = dir.path().join("file.txt");
    let trash = dir.path().join("fixture-trash");
    fs::create_dir(&trash).unwrap();
    let open = || {
        let trash = trash.clone();
        DatabaseWriter::open_with_trash(&path, move |entry| {
            fs::rename(entry, trash.join(entry.file_name().unwrap()))
        })
        .unwrap()
    };
    let writer = open();
    fs::write(&source, "active copy").unwrap();
    let staging = root.join("blobs/.staging");
    let scratch = staging.join(uuid::Uuid::new_v4().to_string());
    let progress = |progress| {
        if matches!(progress, FileProgress::Reading { .. }) {
            let lock = fs::File::open(root.join(".file-operations.lock")).unwrap();
            assert!(matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock)));
            fs::write(&scratch, "interrupted Swift move").unwrap();
            open().clean_storage(0, 30).unwrap();
            assert!(scratch.exists());
            assert_eq!(fs::read_dir(&staging).unwrap().count(), 2);
        }
        true
    };
    let copy = writer
        .file_lifecycle()
        .with_progress(&progress)
        .import_files(&[source], Zone::Library, StorageMode::Copy, None)
        .unwrap();
    open().clean_storage(0, 30).unwrap();
    assert!(!scratch.exists());
    assert_eq!(
        fs::read_to_string(trash.join(scratch.file_name().unwrap())).unwrap(),
        "interrupted Swift move"
    );
    let reader = DatabaseReader::open(&path).unwrap();
    assert_eq!(
        fs::read_to_string(&reader.file_paths(copy).unwrap()[0]).unwrap(),
        "active copy"
    );
}

#[test]
fn cleanup_reconciles_swift_thumbnails_and_preserves_active_exports_and_undoable_shared_files() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    let db = store.join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&db).unwrap();
    let reader = DatabaseReader::open(&db).unwrap();
    let file = dir.path().join("sample.txt");
    fs::write(&file, "shared").unwrap();
    let copy = writer
        .import_files(
            std::slice::from_ref(&file),
            Zone::Library,
            StorageMode::Copy,
            None,
        )
        .unwrap();
    let other = writer
        .import_files(&[file], Zone::Library, StorageMode::Copy, None)
        .unwrap();
    let export = reader.file_paths(copy).unwrap().remove(0);
    writer.mark_deleted(&[copy]).unwrap();
    writer.empty_recently_deleted().unwrap();
    writer.mark_deleted(&[other]).unwrap();
    let image = writer
        .save_clipboard(
            &[wdrop_persistence::Representation {
                item_index: 0,
                type_id: "public.png".into(),
                data: vec![1, 2, 3],
            }],
            None,
            None,
        )
        .unwrap()
        .unwrap();
    let hash: String = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row("SELECT contentHash FROM item WHERE rowID=?", [image], |r| {
            r.get(0)
        })
        .unwrap();
    let thumbnails = store.join("thumbnails");
    fs::create_dir_all(&thumbnails).unwrap();
    let prefix = wdrop_domain::sha256_hex(format!("clip:{hash}").as_bytes());
    let active = thumbnails.join(format!("{}-480.wthumb", &prefix[..32]));
    let stale = thumbnails.join("orphan-480.wthumb");
    for path in [&active, &stale] {
        fs::write(path, "thumbnail").unwrap();
    }
    writer.clean_storage(0, 30).unwrap();
    assert!(active.exists() && !stale.exists());
    writer.restore(&[other]).unwrap();
    writer.mark_deleted(&[image]).unwrap();
    writer.clean_storage(0, 30).unwrap();
    assert!(!active.exists());
    assert_eq!(fs::read_to_string(export).unwrap(), "shared");
    assert_eq!(
        fs::read_to_string(&reader.file_paths(other).unwrap()[0]).unwrap(),
        "shared"
    );
}

#[test]
fn disconnected_volume_keeps_the_source_and_the_shared_blob_for_retry() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    let db = store.join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&db).unwrap();
    #[cfg(windows)]
    let missing = {
        let drive = ('D'..='Z')
            .find(|letter| !std::path::Path::new(&format!("{letter}:\\")).exists())
            .expect("a free drive letter");
        std::path::PathBuf::from(format!("{drive}:\\"))
    };
    #[cfg(not(windows))]
    let missing = std::path::Path::new("/Volumes").to_owned();
    let missing = missing.join(format!("wdrop-test-{}", uuid::Uuid::new_v4()));
    let unavailable = missing.join("document.txt");
    assert!(matches!(
        writer.import_files(
            std::slice::from_ref(&unavailable),
            Zone::Library,
            StorageMode::Moved,
            None
        ),
        Err(PersistenceError::VolumeUnavailable(_))
    ));
    let source = dir.path().join("document.txt");
    fs::write(&source, "saved content").unwrap();
    let moved = writer
        .import_files(
            std::slice::from_ref(&source),
            Zone::Shelf,
            StorageMode::Moved,
            None,
        )
        .unwrap();
    let reader = DatabaseReader::open(&db).unwrap();
    let id = reader.recent_items("library", 1).unwrap()[0].id.unwrap();
    let duplicate = dir.path().join("duplicate.txt");
    fs::write(&duplicate, "saved content").unwrap();
    let copy = writer
        .import_files(&[duplicate], Zone::Library, StorageMode::Copy, None)
        .unwrap();
    let fixture = rusqlite::Connection::open(&db).unwrap();
    fixture
        .execute(
            "UPDATE item SET originalPath=? WHERE rowID=?",
            rusqlite::params![unavailable.to_str(), moved],
        )
        .unwrap();
    assert!(matches!(
        writer.put_back(id),
        Err(PersistenceError::VolumeUnavailable(_))
    ));
    assert!(!missing.exists());
    assert_eq!(
        fs::read_to_string(&reader.file_paths(moved).unwrap()[0]).unwrap(),
        "saved content"
    );
    fixture
        .execute(
            "UPDATE item SET originalPath=? WHERE rowID=?",
            rusqlite::params![source.to_str(), moved],
        )
        .unwrap();
    writer.put_back(id).unwrap();
    writer.clean_storage(0, 30).unwrap();
    assert_eq!(fs::read_to_string(source).unwrap(), "saved content");
    assert_eq!(
        fs::read_to_string(&reader.file_paths(copy).unwrap()[0]).unwrap(),
        "saved content"
    );
}

#[test]
fn failed_export_cleans_only_its_own_new_outbox_directories() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    let db = store.join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&db).unwrap();
    let paths = ["one.txt", "two.txt"].map(|name| dir.path().join(name));
    for path in &paths {
        fs::write(path, path.to_str().unwrap()).unwrap();
    }
    let row = writer
        .import_files(&paths, Zone::Library, StorageMode::Copy, None)
        .unwrap();
    let reader = DatabaseReader::open(&db).unwrap();
    let active = reader.file_paths(row).unwrap();
    let fixture = rusqlite::Connection::open(&db).unwrap();
    fixture
        .execute("UPDATE item SET blobHash=NULL WHERE title='two.txt'", [])
        .unwrap();
    assert!(reader.file_paths(row).is_err());
    assert_eq!(fs::read_dir(store.join("outbox")).unwrap().count(), 2);
    for path in active {
        assert!(path.exists());
    }
}
