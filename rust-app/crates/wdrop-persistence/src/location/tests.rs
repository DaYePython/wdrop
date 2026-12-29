use super::*;
use crate::{
    DatabaseReader,
    backup::{self, Cancellation, tests::fixture},
};

fn locations(root: &Path) -> Locations {
    Locations::new(
        root.join("users/wdrop"),
        &root.join("install/wdrop.app/Contents/MacOS/wdrop"),
        root.join("user/config.json"),
    )
    .unwrap()
}

fn has(paths: &AppPaths, query: &str) -> bool {
    !DatabaseReader::open(&paths.database())
        .unwrap()
        .search_items("clipboard", query, 1)
        .unwrap()
        .is_empty()
}

#[test]
fn default_prefers_installation_then_falls_back_only_on_first_run() {
    let temp = tempfile::tempdir().unwrap();
    let locations = locations(temp.path());
    let opened = locations.open(|| Ok(())).unwrap();
    assert_eq!(opened.paths.root, temp.path().join("install/wdrop-data"));
    assert!(!opened.fallback);
    fs::rename(&opened.paths.root, temp.path().join("offline")).unwrap();
    assert!(locations.open(|| Ok(())).is_err());
    assert!(!opened.paths.root.exists());
    let fallback = Locations::new(
        temp.path().join("user/wdrop-rust-dev"),
        &temp.path().join("blocked/wdrop.exe"),
        temp.path().join("config.json"),
    )
    .unwrap();
    fs::write(temp.path().join("blocked"), b"file").unwrap();
    let opened = fallback.open(|| Ok(())).unwrap();
    assert!(opened.fallback);
    assert_eq!(opened.paths.root, fallback.legacy);
}

#[test]
fn existing_store_migrates_on_restart_and_can_switch_back() {
    let temp = tempfile::tempdir().unwrap();
    let locations = locations(temp.path());
    let old = fixture(&temp.path().join("users"), "wdrop");
    let first = locations.open(|| Ok(())).unwrap();
    assert_eq!(first.paths, old);
    let target = temp.path().join("新 目录");
    fs::create_dir(&target).unwrap();
    assert!(locations.plan(&old, &old.blobs()).is_err());
    assert!(locations.plan(&old, temp.path()).is_err());
    let plan = locations.plan(&old, &target).unwrap();
    locations.schedule(&old, plan).unwrap();
    let writer = DatabaseWriter::open(&old.database()).unwrap();
    writer
        .save_clipboard_text("late writes", None, None)
        .unwrap();
    assert!(matches!(
        locations.open(|| Ok(())),
        Err(TransferError::Busy)
    ));
    drop(writer);
    let second = locations.open(|| Ok(())).unwrap();
    assert_eq!(second.paths.root, target.canonicalize().unwrap());
    assert!(has(&second.paths, "late writes"));
    assert!(has(&old, "wdrop"));
    let change = locations.prepare_rollback(&second.paths).unwrap();
    locations.schedule(&second.paths, change).unwrap();
    assert_eq!(
        locations.open(|| Ok(())).unwrap().paths.root,
        old.root.canonicalize().unwrap()
    );
}

#[test]
fn recovery_rejects_nested_folders_but_allows_replacing_an_offline_path() {
    let temp = tempfile::tempdir().unwrap();
    let locations = locations(temp.path());
    let original = locations.open(|| Ok(())).unwrap().paths;
    let nested = original.root.join("nested");
    fs::create_dir(&nested).unwrap();
    assert!(matches!(
        locations.recover(Some(&nested)),
        Err(TransferError::Overlap)
    ));
    assert!(!nested.join("wdrop.sqlite").exists());
    assert_eq!(locations.recovery_paths().0, original.root);
    let other = fixture(temp.path(), "other");
    fs::rename(&original.root, temp.path().join("disconnected")).unwrap();
    locations.recover(Some(&other.root)).unwrap();
    let reopened = locations.open(|| Ok(())).unwrap();
    assert!(has(&reopened.paths, "other"));
    assert_eq!(reopened.previous, Some(original.root.clone()));
    assert!(!original.root.exists());
}

#[test]
fn switching_checks_for_another_writer_at_restart() {
    let temp = tempfile::tempdir().unwrap();
    let locations = locations(temp.path());
    let original = locations.open(|| Ok(())).unwrap().paths;
    let other = fixture(temp.path(), "second");
    let plan = locations.plan(&original, &other.root).unwrap();
    locations.schedule(&original, plan).unwrap();
    let writer = DatabaseWriter::open(&other.database()).unwrap();
    assert!(matches!(
        locations.open(|| Ok(())),
        Err(TransferError::Busy)
    ));
    assert_eq!(locations.recovery_paths().0, original.root);
    drop(writer);
    assert!(has(&locations.open(|| Ok(())).unwrap().paths, "second"));
}

#[test]
fn restore_retries_after_interruption_and_keeps_local_authorizations_paused() {
    let temp = tempfile::tempdir().unwrap();
    let locations = locations(temp.path());
    let old = fixture(&temp.path().join("users"), "wdrop");
    let incoming = fixture(temp.path(), "incoming");
    let backup = temp.path().join("incoming.wdropbackup");
    let cancel = Cancellation::default();
    backup::export(&incoming, true, &backup, None, &cancel).unwrap();
    locations.open(|| Ok(())).unwrap();
    let peer = crate::lan::Pair {
        peer: [2; 32],
        session: Uuid::new_v4(),
        name: "Local pair".into(),
    };
    let lan = crate::lan::Store::open(&old.database(), [1; 32]).unwrap();
    lan.pair(&peer).unwrap();
    DatabaseWriter::open(&old.database())
        .unwrap()
        .save_clipboard_text("not sent yet", None, None)
        .unwrap();
    assert!(!lan.pending(peer.peer).unwrap().is_empty());
    drop(lan);
    let prepared = backup::prepare_restore(&old, &backup, None, &cancel).unwrap();
    locations.schedule(&old, Change::Restore(prepared)).unwrap();
    assert!(locations.open(|| Err(TransferError::Busy)).is_err());
    assert!(locations.has_pending());
    let mut paused = false;
    let restored = locations
        .open(|| {
            paused = true;
            Ok(())
        })
        .unwrap();
    assert!(paused && has(&restored.paths, "incoming"));
    assert!(!has(&old, "wdrop"));
    let previous = store(restored.previous.as_ref().unwrap());
    assert!(has(&previous, "wdrop"));
    assert!(!crate::lan::Store::enabled(&old.database()).unwrap());
    let lan = crate::lan::Store::open(&old.database(), [1; 32]).unwrap();
    assert_eq!(lan.pairs().unwrap(), vec![peer]);
    assert!(lan.pending([2; 32]).unwrap().is_empty());
    drop(lan);
    let db = database::reader(&old.database()).unwrap();
    assert!(
        db.prepare("SELECT 1 FROM agentClient WHERE clientKey='private-session-id'")
            .unwrap()
            .exists([])
            .unwrap()
    );
    drop(db);
    let rollback = locations.prepare_rollback(&old).unwrap();
    locations.schedule(&old, rollback).unwrap();
    locations.open(|| Ok(())).unwrap();
    assert!(has(&old, "wdrop"));
}

#[test]
fn cancelled_install_restores_matching_database_and_files() {
    let temp = tempfile::tempdir().unwrap();
    let locations = locations(temp.path());
    let old = fixture(&temp.path().join("users"), "wdrop");
    let incoming = fixture(temp.path(), "replacement");
    let backup = temp.path().join("restore.wdropbackup");
    let cancel = Cancellation::default();
    backup::export(&incoming, true, &backup, None, &cancel).unwrap();
    locations.open(|| Ok(())).unwrap();
    let prepared = backup::prepare_restore(&old, &backup, None, &cancel).unwrap();
    locations.schedule(&old, Change::Restore(prepared)).unwrap();
    assert!(locations.open(|| Err(TransferError::Busy)).is_err());
    locations.recover(None).unwrap();
    assert!(has(&old, "wdrop"));
    database::verify_blobs(&old).unwrap();
    assert!(!locations.has_pending());
}
