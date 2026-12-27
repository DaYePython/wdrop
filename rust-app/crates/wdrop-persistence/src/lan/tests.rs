use super::*;
use crate::{DatabaseReader, ItemSummary, ManagementAction};
use tempfile::TempDir;

struct Node {
    _dir: TempDir,
    db: DatabaseWriter,
    store: Store,
    pair: Pair,
}

impl Node {
    fn new(local: u8, remote: u8) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wdrop.sqlite");
        let store = Store::open(&path, [local; 32]).unwrap();
        let db = DatabaseWriter::open(&path).unwrap();
        let pair = Pair {
            peer: [remote; 32],
            session: Uuid::from_bytes([42; 16]),
            name: "test".into(),
        };
        store.pair(&pair).unwrap();
        Self {
            _dir: dir,
            db,
            store,
            pair,
        }
    }
    fn restart(self, local: u8) -> Self {
        let Self {
            _dir,
            db,
            store,
            pair,
        } = self;
        let path = db.database_path();
        drop(store);
        drop(db);
        Self {
            _dir,
            store: Store::open(&path, [local; 32]).unwrap(),
            db: DatabaseWriter::open(&path).unwrap(),
            pair,
        }
    }
    fn capture(&self, text: &str) -> i64 {
        self.db
            .save_clipboard_text(text, None, None)
            .unwrap()
            .unwrap()
    }
    fn items(&self) -> Vec<ItemSummary> {
        DatabaseReader::open(&self.db.database_path())
            .unwrap()
            .recent_items("clipboard", 50)
            .unwrap()
    }
    fn send(&self, to: &Node) {
        let changes = self.store.pending(self.pair.peer).unwrap();
        to.store.receive(&to.pair, &changes).unwrap();
        self.store.acknowledge(&self.pair, &changes).unwrap();
    }
}

#[test]
fn paired_image_history_round_trips_pixels_without_private_formats() {
    let a = Node::new(1, 2);
    let b = Node::new(2, 1);
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(2, 3)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let image = Representation {
        item_index: 0,
        type_id: "public.png".into(),
        data: png.into_inner(),
    };
    let metadata = Representation {
        item_index: 0,
        type_id: "com.example.private".into(),
        data: b"local".to_vec(),
    };
    let row =
        a.db.save_clipboard(&[metadata, image.clone()], None, None)
            .unwrap()
            .unwrap();
    assert!(a.store.pending_for(a.pair.peer, false).unwrap().is_empty());
    a.send(&b);
    assert_eq!(b.items().len(), 1);
    let item = &b.items()[0];
    assert_eq!(item.kind, "image");
    assert!(!item.is_file);
    assert_eq!(item.source_app.as_deref(), Some(Item::OTHER_DEVICE_SOURCE));
    assert_eq!(item.source_app_name.as_deref(), Some("test"));
    let reader = DatabaseReader::open(&b.db.database_path()).unwrap();
    assert_eq!(reader.representations(item.row_id).unwrap(), [image]);
    assert!(b.store.pending(b.pair.peer).unwrap().is_empty());
    a.db.mark_deleted(&[row]).unwrap();
    a.send(&b);
    assert!(b.items().is_empty());
    a.db.restore(&[row]).unwrap();
    a.send(&b);
    assert_eq!(b.items().len(), 1);
}

#[test]
fn paired_files_survive_restart_and_export_locally_in_order() {
    let a = Node::new(1, 2);
    let b = Node::new(2, 1);
    let dir = tempfile::tempdir().unwrap();
    let paths = [dir.path().join("文 档.bin"), dir.path().join("zero.txt")];
    std::fs::write(&paths[0], [0, 255, 1]).unwrap();
    std::fs::write(&paths[1], []).unwrap();
    let row = a.db.save_clipboard_files(&paths, None, None).unwrap();
    std::fs::write(&paths[0], "later edit").unwrap();
    std::fs::remove_file(&paths[1]).unwrap();
    let a = a.restart(1);
    let changes = a.store.pending(a.pair.peer).unwrap();
    assert_eq!(changes.len(), 1);
    assert!(
        !serde_json::to_string(&changes)
            .unwrap()
            .contains(dir.path().to_str().unwrap())
    );
    b.store.receive(&b.pair, &changes).unwrap();
    a.send(&b);
    let b = b.restart(2);
    assert_eq!(b.items().len(), 1);
    let item = &b.items()[0];
    assert!(item.is_file && item.is_stack);
    let reader = DatabaseReader::open(&b.db.database_path()).unwrap();
    let files = reader.file_paths(item.row_id).unwrap();
    assert_eq!(files.len(), 2);
    for (local, original) in files.iter().zip(&paths) {
        assert!(
            local
                .canonicalize()
                .unwrap()
                .starts_with(b._dir.path().join("outbox").canonicalize().unwrap())
        );
        assert_eq!(local.file_name(), original.file_name());
    }
    assert_eq!(std::fs::read(&files[0]).unwrap(), [0, 255, 1]);
    assert_eq!(std::fs::read(&files[1]).unwrap(), b"");
    a.db.mark_deleted(&[row]).unwrap();
    a.send(&b);
    assert!(b.items().is_empty());
    assert_eq!(std::fs::read(&paths[0]).unwrap(), b"later edit");
    a.db.restore(&[row]).unwrap();
    a.send(&b);
    let restored = b.items();
    assert_eq!(restored.len(), 1);
    let paths = DatabaseReader::open(&b.db.database_path())
        .unwrap()
        .file_paths(restored[0].row_id)
        .unwrap();
    assert_eq!(std::fs::read(&paths[0]).unwrap(), [0, 255, 1]);
    assert_eq!(std::fs::read(&paths[1]).unwrap(), b"");
}

#[test]
fn oversized_files_stay_local_without_revoking_older_shared_content() {
    let a = Node::new(1, 2);
    let b = Node::new(2, 1);
    let shared = a.capture("existing shared text");
    a.send(&b);

    let source = a._dir.path().join("too-large.bin");
    std::fs::write(&source, vec![7; MAX_MEDIA_BYTES + 1]).unwrap();
    let file =
        a.db.save_clipboard_files(&[source.clone()], None, None)
            .unwrap();
    assert_ne!(file, shared);
    assert!(a.store.pending(a.pair.peer).unwrap().is_empty());
    assert_eq!(a.items().len(), 2);
    assert_eq!(b.items().len(), 1);
    assert_eq!(
        std::fs::metadata(source).unwrap().len(),
        (MAX_MEDIA_BYTES + 1) as u64
    );
}

#[test]
fn existing_writer_tracks_captures_after_lan_storage_is_created() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&path).unwrap();
    let store = Store::open(&path, [1; 32]).unwrap();
    let pair = Pair {
        peer: [2; 32],
        session: Uuid::new_v4(),
        name: "peer".into(),
    };
    store.pair(&pair).unwrap();

    writer
        .save_clipboard_text("captured after pairing", None, None)
        .unwrap();

    assert_eq!(store.pending(pair.peer).unwrap().len(), 1);
}

#[test]
fn cloud_opt_out_keeps_local_history_private_until_an_allowed_recapture() {
    let a = Node::new(1, 2);
    let b = Node::new(2, 1);
    let formats = [Representation::plain_text("https://opted-out.example/path")];
    let entry = Entry::new(&formats).unwrap();
    let original =
        a.db.store_clipboard(
            &entry,
            Capture {
                id: Uuid::new_v4(),
                at: Utc::now(),
                source_app: None,
                source_app_name: None,
                pending: false,
                allow_external_processing: false,
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(a.items().len(), 1);
    assert!(a.store.pending(a.pair.peer).unwrap().is_empty());
    let classification = crate::ClassificationStore::open(&a.db.database_path()).unwrap();
    let scope = wdrop_domain::ClassificationScope {
        since: [Some(1.), None, None],
        ignored_apps: Vec::new(),
        excerpt_length: 2000,
        epoch: 0,
    };
    assert!(
        !classification
            .next_batch(&scope, 10)
            .unwrap()
            .iter()
            .any(|candidate| candidate.id == a.items()[0].id.unwrap().as_bytes())
    );
    assert!(
        a.db.links_needing_metadata(
            (Utc::now() - chrono::Duration::days(1)).timestamp() as f64,
            &[],
            10,
        )
        .unwrap()
        .is_empty()
    );
    assert_eq!(a.items()[0].row_id, original);
    assert!(b.items().is_empty());

    a.db.store_clipboard(
        &entry,
        Capture {
            id: Uuid::new_v4(),
            at: Utc::now(),
            source_app: None,
            source_app_name: None,
            pending: false,
            allow_external_processing: true,
        },
    )
    .unwrap();
    assert!(
        classification
            .next_batch(&scope, 10)
            .unwrap()
            .iter()
            .any(|candidate| { candidate.id == a.items()[0].id.unwrap().as_bytes() })
    );
    assert!(
        !a.db
            .links_needing_metadata(
                (Utc::now() - chrono::Duration::days(1)).timestamp() as f64,
                &[],
                10,
            )
            .unwrap()
            .is_empty()
    );
}

#[test]
fn cloud_upload_opt_out_keeps_history_local_and_detaches_lan_shares() {
    let a = Node::new(1, 2);
    let b = Node::new(2, 1);
    a.capture("local history before opt out");
    a.send(&b);
    let id = a.items()[0].id.unwrap();
    assert!(a.store.copy_refs(a.pair.peer, &[id]).unwrap().is_some());

    let formats = [Representation::plain_text("https://opted-out.example/path")];
    let entry = Entry::new(&formats).unwrap();
    let new_row =
        a.db.store_clipboard(
            &entry,
            Capture {
                id: Uuid::new_v4(),
                at: Utc::now(),
                source_app: None,
                source_app_name: None,
                pending: false,
                allow_external_processing: false,
            },
        )
        .unwrap();
    let new_item = a
        .items()
        .into_iter()
        .find(|item| item.row_id == new_row.unwrap())
        .unwrap();
    let file = a._dir.path().join("local.txt");
    std::fs::write(&file, b"local file").unwrap();
    let file_row =
        a.db.store_files(
            std::slice::from_ref(&file),
            wdrop_domain::Zone::Clipboard,
            wdrop_domain::StorageMode::Reference,
            None,
            Capture {
                id: Uuid::new_v4(),
                at: Utc::now(),
                source_app: None,
                source_app_name: None,
                pending: false,
                allow_external_processing: false,
            },
            &[],
        )
        .unwrap()
        .unwrap();

    assert_eq!(a.items().len(), 3);
    assert!(
        a.items()
            .iter()
            .any(|item| item.search_text == "https://opted-out.example/path")
    );
    assert!(a.store.pending(a.pair.peer).unwrap().is_empty());
    assert!(
        a.store
            .copy_refs(a.pair.peer, &[new_item.id.unwrap()])
            .unwrap()
            .is_none()
    );
    let classification = crate::ClassificationStore::open(&a.db.database_path()).unwrap();
    let scope = wdrop_domain::ClassificationScope {
        since: [Some(1.), None, None],
        ignored_apps: Vec::new(),
        excerpt_length: 2000,
        epoch: 0,
    };
    let candidates = classification.next_batch(&scope, 10).unwrap();
    assert!(
        !candidates.iter().any(|candidate| {
            candidate.id == new_item.id.unwrap().as_bytes()
                || candidate.id
                    == a.items()
                        .iter()
                        .find(|item| item.row_id == file_row)
                        .unwrap()
                        .id
                        .unwrap()
                        .as_bytes()
        }),
        "unexpected eligible IDs {:?}; private text ID {:?}; private file ID {:?}",
        candidates
            .iter()
            .map(|candidate| &candidate.id)
            .collect::<Vec<_>>(),
        new_item.id,
        a.items()
            .iter()
            .find(|item| item.row_id == file_row)
            .unwrap()
            .id
    );
    a.db.manage(
        &[(new_item.row_id, new_item.id.unwrap())],
        ManagementAction::EditText("local edit remains private".into()),
    )
    .unwrap();
    assert!(a.store.pending(a.pair.peer).unwrap().is_empty());
    assert_eq!(b.items()[0].search_text, "local history before opt out");
}

#[test]
fn capture_before_pairing_within_one_millisecond_stays_local() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wdrop.sqlite");
    let store = Store::open(&path, [1; 32]).unwrap();
    let pair = Pair {
        peer: [2; 32],
        session: Uuid::new_v4(),
        name: "peer".into(),
    };
    let base = 1_767_000_000_000_000i64;
    let captured_at = DateTime::from_timestamp_micros(base + 400).unwrap();
    let paired_at = DateTime::from_timestamp_micros(base + 900).unwrap();
    store.pair_at(&pair, paired_at).unwrap();

    let formats = [Representation::plain_text("before pairing")];
    let entry = Entry::new(&formats).unwrap();
    store
        .writer
        .store_clipboard(
            &entry,
            Capture {
                id: Uuid::new_v4(),
                at: captured_at,
                source_app: None,
                source_app_name: None,
                pending: false,
                allow_external_processing: true,
            },
        )
        .unwrap();

    assert!(store.pending(pair.peer).unwrap().is_empty());
}

#[test]
fn legacy_millisecond_pairing_time_remains_eligible() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wdrop.sqlite");
    let store = Store::open(&path, [1; 32]).unwrap();
    let pair = Pair {
        peer: [2; 32],
        session: Uuid::new_v4(),
        name: "peer".into(),
    };
    let paired_at = DateTime::from_timestamp_micros(1_767_000_000_000_900).unwrap();
    store
        .writer
        .connection
        .execute(
            "INSERT INTO lan_peer(peer,session,name,pairedAt) VALUES (?,?,?,?)",
            params![
                pair.peer,
                pair.session.as_bytes(),
                pair.name,
                paired_at.timestamp_millis()
            ],
        )
        .unwrap();

    let formats = [Representation::plain_text("legacy pairing")];
    let entry = Entry::new(&formats).unwrap();
    store
        .writer
        .store_clipboard(
            &entry,
            Capture {
                id: Uuid::new_v4(),
                at: paired_at + chrono::Duration::microseconds(400),
                source_app: None,
                source_app_name: None,
                pending: false,
                allow_external_processing: true,
            },
        )
        .unwrap();

    assert_eq!(store.pending(pair.peer).unwrap().len(), 1);
}

#[test]
fn reopening_legacy_history_labels_only_received_clipboard_items() {
    let sender = Node::new(1, 2);
    let receiver = Node::new(2, 1);
    sender.capture("received text");
    sender.capture("known source");
    sender.send(&receiver);
    receiver.capture("local text");
    receiver.store.disable().unwrap();
    receiver
        .db
        .connection
        .execute_batch(
            "UPDATE item SET sourceApp=NULL,
                sourceAppName=CASE WHEN searchText='received text' THEN NULL ELSE sourceAppName END;
             UPDATE item SET sourceAppName='Notes' WHERE searchText='known source';
             PRAGMA lan.user_version=0;",
        )
        .unwrap();

    let path = receiver.db.database_path();
    DatabaseWriter::open(&path).unwrap();
    let items = receiver.items();
    let item = |text: &str| items.iter().find(|item| item.search_text == text).unwrap();
    assert_eq!(
        item("received text").source_app.as_deref(),
        Some(Item::OTHER_DEVICE_SOURCE)
    );
    assert_eq!(
        item("received text").source_app_name.as_deref(),
        Some("test")
    );
    assert_eq!(item("local text").source_app, None);
    assert_eq!(item("known source").source_app, None);
    assert_eq!(
        item("known source").source_app_name.as_deref(),
        Some("Notes")
    );
    assert!(!Store::enabled(&path).unwrap());
    assert_eq!(receiver.store.pending(receiver.pair.peer).unwrap().len(), 1);

    receiver
        .db
        .connection
        .execute_batch(
            "UPDATE item SET sourceAppName=NULL
             WHERE sourceApp=?;
             PRAGMA lan.user_version=1;",
        )
        .unwrap();
    DatabaseWriter::open(&path).unwrap();
    let recovered = receiver
        .items()
        .into_iter()
        .find(|item| item.search_text == "received text")
        .unwrap();
    assert_eq!(recovered.source_app_name.as_deref(), Some("test"));
}

#[test]
fn capture_restart_replay_edit_clear_and_revoke() {
    let a = Node::new(1, 2);
    let b = Node::new(2, 1);
    let row = a.capture("first");
    let reopened = Store::open(&a.db.database_path(), [1; 32]).unwrap();
    assert_eq!(reopened.pairs().unwrap(), [a.pair.clone()]);
    let batch = reopened.pending(a.pair.peer).unwrap();
    assert_eq!(batch.len(), 1);
    b.store.receive(&b.pair, &batch).unwrap();
    b.store.receive(&b.pair, &batch).unwrap();
    let items = b.items();
    assert_eq!(items.len(), 1);
    assert_eq!(
        items[0].source_app.as_deref(),
        Some(Item::OTHER_DEVICE_SOURCE)
    );
    assert_eq!(items[0].source_app_name.as_deref(), Some("test"));
    assert!(b.store.pending(b.pair.peer).unwrap().is_empty());
    a.db.manage(
        &[(row, a.items()[0].id.unwrap())],
        ManagementAction::EditText("second".into()),
    )
    .unwrap();
    reopened.acknowledge(&a.pair, &batch).unwrap();
    a.send(&b);
    assert_eq!(b.items()[0].search_text, "second");
    let ids = [a.items()[0].id.unwrap()];
    let refs = a.store.copy_refs(a.pair.peer, &ids).unwrap().unwrap();
    assert_eq!(
        b.store.copy_text(b.pair.peer, &refs).unwrap().as_deref(),
        Some("second")
    );
    a.db.clear_clipboard_history(None).unwrap();
    a.send(&b);
    b.store.receive(&b.pair, &batch).unwrap();
    assert!(b.items().is_empty());
    assert!(b.store.copy_text(b.pair.peer, &refs).unwrap().is_none());
    b.store.unpair(b.pair.peer).unwrap();
    assert!(b.store.receive(&b.pair, &batch).is_err());
    assert!(b.store.pairs().unwrap().is_empty());
    assert!(
        !b.db
            .connection
            .table_exists(Some("main"), "lan_entry")
            .unwrap()
    );
}

#[test]
fn concurrent_copies_edits_delete_and_restore_converge() {
    let a = Node::new(1, 2);
    let b = Node::new(2, 1);
    let left = a.capture("same");
    let right = b.capture("same");
    a.send(&b);
    b.send(&a);
    assert_eq!(a.items().len(), 1);
    assert_eq!(b.items().len(), 1);
    a.db.manage(
        &[(left, a.items()[0].id.unwrap())],
        ManagementAction::EditText("left edit".into()),
    )
    .unwrap();
    b.db.manage(
        &[(right, b.items()[0].id.unwrap())],
        ManagementAction::EditText("right edit".into()),
    )
    .unwrap();
    a.send(&b);
    b.send(&a);
    assert_eq!(a.items()[0].search_text, "right edit");
    a.db.mark_deleted(&[left]).unwrap();
    b.db.manage(
        &[(right, b.items()[0].id.unwrap())],
        ManagementAction::Rename("other".into()),
    )
    .unwrap();
    b.send(&a);
    a.send(&b);
    assert!(b.items().is_empty());
    a.db.restore(&[left]).unwrap();
    a.send(&b);
    assert_eq!(b.items()[0].search_text, "right edit");
}

#[test]
fn concurrent_recapture_after_pinning_converges_without_changing_detached_records() {
    let mut a = Node::new(1, 2);
    let mut b = Node::new(2, 1);
    let a_old_row = a.capture("same text after pinning");
    let b_old_row = b.capture("same text after pinning");
    let a_old_id = a.items()[0].id.unwrap();
    let b_old_id = b.items()[0].id.unwrap();
    a.db.manage(
        &[(a_old_row, a_old_id)],
        ManagementAction::Rename("A archived title".into()),
    )
    .unwrap();
    b.db.manage(
        &[(b_old_row, b_old_id)],
        ManagementAction::Rename("B archived title".into()),
    )
    .unwrap();
    a.db.pin(&[a_old_row]).unwrap();
    b.db.pin(&[b_old_row]).unwrap();

    let a_archived = DatabaseReader::open(&a.db.database_path())
        .unwrap()
        .recent_items("library", 10)
        .unwrap();
    let b_archived = DatabaseReader::open(&b.db.database_path())
        .unwrap()
        .recent_items("library", 10)
        .unwrap();
    assert_eq!(a_archived.len(), 1);
    assert_eq!(a_archived[0].title, "A archived title");
    assert_eq!(a_archived[0].search_text, "same text after pinning");
    assert_eq!(b_archived.len(), 1);
    assert_eq!(b_archived[0].title, "B archived title");
    assert_eq!(b_archived[0].search_text, "same text after pinning");

    let a_new_row = a.capture("same text after pinning");
    let b_new_row = b.capture("same text after pinning");
    let a_new_id = a.items()[0].id.unwrap();
    let b_new_id = b.items()[0].id.unwrap();
    a.db.manage(
        &[(a_new_row, a_new_id)],
        ManagementAction::Rename("A current title".into()),
    )
    .unwrap();
    b.db.manage(
        &[(b_new_row, b_new_id)],
        ManagementAction::Rename("B current title".into()),
    )
    .unwrap();

    let a_changes = a.store.pending(a.pair.peer).unwrap();
    let b_changes = b.store.pending(b.pair.peer).unwrap();
    assert_eq!(a_changes.len(), 1);
    assert_eq!(b_changes.len(), 1);
    assert!(a_changes[0].revision > 2);
    assert_eq!(a_changes[0].revision, b_changes[0].revision);
    assert_eq!(a_changes[0].key, b_changes[0].key);
    assert_eq!(
        a_changes[0].value.as_ref().unwrap().body,
        Body::Text("same text after pinning".into())
    );
    assert_eq!(
        b_changes[0].value.as_ref().unwrap().body,
        Body::Text("same text after pinning".into())
    );

    b.store.receive(&b.pair, &a_changes).unwrap();
    a.store.acknowledge(&a.pair, &a_changes).unwrap();
    a.store.receive(&a.pair, &b_changes).unwrap();
    b.store.acknowledge(&b.pair, &b_changes).unwrap();
    b.store.receive(&b.pair, &a_changes).unwrap();
    a.store.receive(&a.pair, &b_changes).unwrap();

    assert_eq!(a.items().len(), 1);
    assert_eq!(a.items()[0].search_text, "same text after pinning");
    assert_eq!(a.items()[0].title, "B current title");
    assert_eq!(b.items().len(), 1);
    assert_eq!(b.items()[0].search_text, "same text after pinning");
    assert_eq!(b.items()[0].title, "B current title");
    assert!(a.store.pending(a.pair.peer).unwrap().is_empty());
    assert!(b.store.pending(b.pair.peer).unwrap().is_empty());

    a = a.restart(1);
    b = b.restart(2);
    assert_eq!(a.items().len(), 1);
    assert_eq!(a.items()[0].title, "B current title");
    assert_eq!(b.items().len(), 1);
    assert_eq!(b.items()[0].title, "B current title");
    assert_eq!(
        DatabaseReader::open(&a.db.database_path())
            .unwrap()
            .recent_items("library", 10)
            .unwrap()[0]
            .title,
        "A archived title"
    );
    assert_eq!(
        DatabaseReader::open(&b.db.database_path())
            .unwrap()
            .recent_items("library", 10)
            .unwrap()[0]
            .title,
        "B archived title"
    );
}

#[test]
fn replayed_pre_pin_revision_cannot_resurrect_a_detached_share_after_recapture() {
    let a = Node::new(3, 2);
    let b = Node::new(2, 3);
    a.capture("same text after pinning");
    let before_pin = a.store.pending(a.pair.peer).unwrap();
    a.send(&b);
    let received_id = b.items()[0].id.unwrap();
    b.db.pin(&[b.items()[0].row_id]).unwrap();
    let recaptured = b.capture("same text after pinning");
    let recaptured_id = b.items()[0].id.unwrap();
    assert_ne!(received_id, recaptured_id);

    let pending = b.store.pending(b.pair.peer).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].key, before_pin[0].key);
    assert!(pending[0].revision > before_pin[0].revision);

    b.store.receive(&b.pair, &before_pin).unwrap();
    assert_eq!(b.items().len(), 1);
    assert_eq!(b.items()[0].row_id, recaptured);
    assert_eq!(b.items()[0].title, "same text after pinning");
    assert_eq!(
        DatabaseReader::open(&b.db.database_path())
            .unwrap()
            .recent_items("library", 10)
            .unwrap()[0]
            .id,
        Some(received_id)
    );
}

#[test]
fn remote_tombstone_preserves_a_local_item_shared_with_another_peer() {
    let a = Node::new(1, 2);
    let b = Node::new(2, 1);
    let c = Node::new(3, 2);
    let b_to_c = Pair {
        peer: [3; 32],
        session: Uuid::from_bytes([43; 16]),
        name: "third".into(),
    };
    let c_from_b = Pair {
        peer: [2; 32],
        session: b_to_c.session,
        name: "second".into(),
    };
    b.store.pair(&b_to_c).unwrap();
    c.store.pair(&c_from_b).unwrap();

    let b_row = b.capture("captured on the middle device");
    let to_c = b.store.pending(b_to_c.peer).unwrap();
    c.store.receive(&c_from_b, &to_c).unwrap();
    b.store.acknowledge(&b_to_c, &to_c).unwrap();
    assert_eq!(c.items().len(), 1);

    let a_row = a.capture("captured on the middle device");
    a.send(&b);
    assert_eq!(b.items().len(), 1);
    let b_id = b.items()[0].id.unwrap();
    b.db.manage(
        &[(b_row, b_id)],
        ManagementAction::EditText("middle device revision".into()),
    )
    .unwrap();
    assert_eq!(
        b.store.pending(b_to_c.peer).unwrap()[0]
            .value
            .as_ref()
            .unwrap()
            .body,
        Body::Text("middle device revision".into())
    );

    a.db.mark_deleted(&[a_row]).unwrap();
    a.send(&b);

    assert_eq!(b.items().len(), 1);
    assert_eq!(b.items()[0].row_id, b_row);
    assert_eq!(
        b.store.pending(b_to_c.peer).unwrap()[0]
            .value
            .as_ref()
            .unwrap()
            .body,
        Body::Text("middle device revision".into())
    );
    assert!(
        b.store
            .copy_refs(b_to_c.peer, &[b.items()[0].id.unwrap()])
            .unwrap()
            .is_some()
    );
}

#[test]
fn incoming_peer_revision_cannot_rewrite_a_different_peer_copy() {
    let a = Node::new(3, 1);
    let b = Node::new(1, 3);
    let c = Node::new(2, 1);
    let b_to_c = Pair {
        peer: [2; 32],
        session: Uuid::from_bytes([43; 16]),
        name: "third".into(),
    };
    let c_from_b = Pair {
        peer: [1; 32],
        session: b_to_c.session,
        name: "middle".into(),
    };
    b.store.pair(&b_to_c).unwrap();
    c.store.pair(&c_from_b).unwrap();

    let b_row = b.capture("captured on B");
    let b_id = b.items()[0].id.unwrap();
    let initial = b.store.pending(b_to_c.peer).unwrap();
    c.store.receive(&c_from_b, &initial).unwrap();
    b.store.acknowledge(&b_to_c, &initial).unwrap();
    assert_eq!(c.items()[0].search_text, "captured on B");

    a.capture("captured on B");
    let a_row = a.items()[0].row_id;
    a.db.manage(
        &[(a_row, a.items()[0].id.unwrap())],
        ManagementAction::EditText("A private revision".into()),
    )
    .unwrap();
    a.send(&b);

    assert_eq!(b.items().len(), 2);
    assert_eq!(
        b.items()
            .iter()
            .find(|item| item.row_id == b_row)
            .unwrap()
            .search_text,
        "captured on B"
    );
    assert!(
        b.items()
            .iter()
            .any(|item| item.search_text == "A private revision")
    );
    let reference = b.store.copy_refs(b_to_c.peer, &[b_id]).unwrap().unwrap();
    assert_eq!(
        b.store
            .copy_text(b_to_c.peer, &reference)
            .unwrap()
            .as_deref(),
        Some("captured on B")
    );
    assert_eq!(c.items().len(), 1);
    assert_eq!(c.items()[0].search_text, "captured on B");

    b.db.manage(
        &[(b_row, b_id)],
        ManagementAction::EditText("B private to its direct peers".into()),
    )
    .unwrap();
    let updated = b.store.pending(b_to_c.peer).unwrap();
    c.store.receive(&c_from_b, &updated).unwrap();
    b.store.acknowledge(&b_to_c, &updated).unwrap();
    assert_eq!(c.items().len(), 1);
    assert_eq!(c.items()[0].search_text, "B private to its direct peers");
    assert!(
        !c.items()
            .iter()
            .any(|item| item.search_text == "A private revision")
    );
}

#[test]
fn concurrent_withdrawal_keeps_the_offline_peers_pending_deletion_after_restart() {
    let a = Node::new(1, 2);
    let b = Node::new(2, 1);
    let c = Node::new(3, 1);
    let to_c = Pair {
        peer: [3; 32],
        session: Uuid::new_v4(),
        name: "offline".into(),
    };
    let from_a = Pair {
        session: to_c.session,
        ..c.pair.clone()
    };
    a.store.pair(&to_c).unwrap();
    c.store.pair(&from_a).unwrap();
    let row = a.capture("withdraw from both peers");
    a.send(&b);
    let original = a.store.pending(to_c.peer).unwrap();
    c.store.receive(&from_a, &original).unwrap();
    assert_eq!(c.items().len(), 1);

    // B wins the equal-revision deletion while C is still offline.
    a.db.mark_deleted(&[row]).unwrap();
    b.db.mark_deleted(&[b.items()[0].row_id]).unwrap();
    b.send(&a);
    let a = a.restart(1);
    a.store.acknowledge(&to_c, &original).unwrap();
    let replay = a.store.pending(to_c.peer).unwrap();
    assert_eq!(replay.len(), 1);
    assert_eq!(replay[0].key, original[0].key);
    assert!(replay[0].revision > original[0].revision);
    assert!(replay[0].value.is_none());
    c.store.receive(&from_a, &replay).unwrap();
    a.store.acknowledge(&to_c, &replay).unwrap();
    assert!(c.items().is_empty());
    assert!(a.store.pending(to_c.peer).unwrap().is_empty());
}

#[test]
fn copy_selection_requires_every_current_shared_revision_in_order() {
    let a = Node::new(1, 2);
    for index in 0..65 {
        a.capture(&format!("selection {index:02}"));
    }
    let items = DatabaseReader::open(&a.db.database_path())
        .unwrap()
        .recent_items("clipboard", 100)
        .unwrap();
    let mut ordered = items
        .iter()
        .map(|item| item.id.unwrap())
        .collect::<Vec<_>>();
    ordered.sort_by_key(|id| {
        items
            .iter()
            .find(|item| item.id == Some(*id))
            .unwrap()
            .search_text
            .clone()
    });

    assert!(a.store.copy_refs(a.pair.peer, &[]).unwrap().is_none());
    assert!(
        a.store
            .copy_refs(a.pair.peer, &ordered[..1])
            .unwrap()
            .is_some()
    );
    let sixty_four = a
        .store
        .copy_refs(a.pair.peer, &ordered[..64])
        .unwrap()
        .unwrap();
    assert_eq!(sixty_four.len(), 64);
    assert_eq!(
        a.store
            .copy_text(a.pair.peer, &sixty_four)
            .unwrap()
            .unwrap(),
        (0..64)
            .map(|index| format!("selection {index:02}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(a.store.copy_refs(a.pair.peer, &ordered).unwrap().is_none());

    let pinned = items
        .iter()
        .find(|item| item.search_text == "selection 00")
        .unwrap();
    a.db.pin(&[pinned.row_id]).unwrap();
    assert!(
        a.store
            .copy_refs(a.pair.peer, &ordered[..64])
            .unwrap()
            .is_none()
    );
    assert!(
        a.store
            .copy_refs(a.pair.peer, &ordered[1..65])
            .unwrap()
            .is_some()
    );
}

#[test]
fn edits_renames_and_undo_update_the_original_shared_item() {
    let a = Node::new(1, 2);
    let b = Node::new(2, 1);
    let row = a.capture("original body");
    a.send(&b);
    assert_eq!(b.items().len(), 1);
    let remote_id = b.items()[0].id.unwrap();

    let local_id = a.items()[0].id.unwrap();
    a.db.manage(
        &[(row, local_id)],
        ManagementAction::EditText("edited body".into()),
    )
    .unwrap();
    a.db.manage(
        &[(row, local_id)],
        ManagementAction::Rename("Shared title".into()),
    )
    .unwrap();
    a.send(&b);

    assert_eq!(b.items().len(), 1);
    assert_eq!(b.items()[0].id, Some(remote_id));
    assert_eq!(b.items()[0].search_text, "edited body");
    assert_eq!(b.items()[0].title, "Shared title");

    let undo =
        a.db.mutate_library(&[(row, local_id)], ManagementAction::Delete)
            .unwrap();
    a.db.undo_library_mutation(undo).unwrap();
    a.send(&b);

    assert_eq!(b.items().len(), 1);
    assert_eq!(b.items()[0].id, Some(remote_id));
    assert_eq!(b.items()[0].search_text, "edited body");
    assert_eq!(b.items()[0].title, "Shared title");
}

#[test]
fn private_old_and_relayed_records_stay_local() {
    let a = Node::new(1, 2);
    let b = Node::new(2, 1);
    let other = Pair {
        peer: [3; 32],
        session: Uuid::new_v4(),
        name: "third".into(),
    };
    b.store.pair(&other).unwrap();
    a.capture("4111 1111 1111 1111");
    a.db.add_text("Library only", None).unwrap();
    a.db.save_clipboard_text(
        &format!("{}4111111111111111", "a".repeat(100_002)),
        None,
        None,
    )
    .unwrap();
    let row = a.capture("ordinary");
    a.send(&b);
    assert_eq!(b.items().len(), 1);
    assert!(b.store.pending(other.peer).unwrap().is_empty());
    assert!(
        b.store
            .copy_refs(other.peer, &[b.items()[0].id.unwrap()])
            .unwrap()
            .is_none()
    );
    a.db.manage(
        &[(row, a.items()[0].id.unwrap())],
        ManagementAction::SetSensitive(true),
    )
    .unwrap();
    a.send(&b);
    assert!(b.items().is_empty());
    a.store.unpair(a.pair.peer).unwrap();
    a.capture("before");
    a.store.pair(&a.pair).unwrap();
    assert!(a.store.pending(a.pair.peer).unwrap().is_empty());
    a.capture("before");
    assert_eq!(a.store.pending(a.pair.peer).unwrap().len(), 1);
    a.store.disable().unwrap();
    a.capture("after disable");
    assert!(!Store::enabled(&a.db.database_path()).unwrap());
    assert_eq!(a.store.pending(a.pair.peer).unwrap().len(), 1);
}

#[test]
fn expired_history_stays_local_after_restart_and_late_edits() {
    let a = Node::new(1, 2);
    let b = Node::new(2, 1);
    let row = a.capture("expires only on B");
    let original = a.store.pending(a.pair.peer).unwrap();
    a.send(&b);
    let ids = [b.items()[0].id.unwrap()];
    let copy = b.store.copy_refs(b.pair.peer, &ids).unwrap().unwrap();
    let now = Utc::now() + chrono::Duration::days(2);
    let short = wdrop_domain::RegisteredPreferenceDefaults {
        clipboard_retention_days: 1,
        ..Default::default()
    };
    assert_eq!(
        a.db.trim_clipboard_history(&Default::default(), now)
            .unwrap(),
        0
    );
    assert_eq!(b.db.trim_clipboard_history(&short, now).unwrap(), 1);
    let b = b.restart(2);
    assert!(b.store.pending(b.pair.peer).unwrap().is_empty());
    assert_eq!(a.items()[0].search_text, "expires only on B");
    assert_eq!(
        a.store.copy_text(a.pair.peer, &copy).unwrap().as_deref(),
        Some("expires only on B")
    );
    assert!(b.store.copy_text(b.pair.peer, &copy).unwrap().is_none());
    a.db.manage(
        &[(row, a.items()[0].id.unwrap())],
        ManagementAction::EditText("late edit".into()),
    )
    .unwrap();
    a.send(&b);
    b.store.receive(&b.pair, &original).unwrap();
    assert!(b.items().is_empty());
    assert!(b.store.copy_refs(b.pair.peer, &ids).unwrap().is_none());
    assert!(b.store.copy_text(b.pair.peer, &copy).unwrap().is_none());
}

#[test]
fn replay_and_copy_require_the_same_current_revision_even_on_rename() {
    let a = Node::new(1, 2);
    let b = Node::new(2, 1);
    let row = a.capture("unchanged body");
    let id = a.items()[0].id.unwrap();
    let old = a.store.copy_refs(a.pair.peer, &[id]).unwrap().unwrap();
    a.send(&b);
    a.db.manage(
        &[(row, id)],
        ManagementAction::Rename("updated title".into()),
    )
    .unwrap();
    let current = a.store.copy_refs(a.pair.peer, &[id]).unwrap().unwrap();
    assert!(a.store.copy_text(a.pair.peer, &old).unwrap().is_none());
    assert!(b.store.copy_text(b.pair.peer, &current).unwrap().is_none());
    a.send(&b);
    assert_eq!(b.items()[0].title, "updated title");
    assert!(b.store.copy_text(b.pair.peer, &old).unwrap().is_none());
    assert_eq!(
        b.store.copy_text(b.pair.peer, &current).unwrap().as_deref(),
        Some("unchanged body")
    );
}

#[test]
fn trimming_preserves_an_unsent_manual_withdrawal() {
    let a = Node::new(1, 2);
    let b = Node::new(2, 1);
    let deleted = a.capture("withdraw this");
    a.capture("expire locally");
    a.send(&b);
    a.db.mark_deleted(&[deleted]).unwrap();
    let now = Utc::now() + chrono::Duration::days(60);
    assert_eq!(
        a.db.trim_clipboard_history(&Default::default(), now)
            .unwrap(),
        2
    );
    let a = a.restart(1);
    let changes = a.store.pending(a.pair.peer).unwrap();
    assert_eq!(changes.len(), 1);
    assert!(changes[0].value.is_none());
    a.send(&b);
    assert_eq!(b.items().len(), 1);
    assert_eq!(b.items()[0].search_text, "expire locally");
    assert!(a.store.pending(a.pair.peer).unwrap().is_empty());
}

#[test]
fn expiration_also_detaches_a_peer_that_previously_withdrew_its_copy() {
    let a = Node::new(1, 2);
    let b = Node::new(2, 1);
    let other = Pair {
        peer: [3; 32],
        session: Uuid::new_v4(),
        name: "other".into(),
    };
    b.store.pair(&other).unwrap();
    b.capture("shared with both peers");
    b.send(&a);
    let row = a.items()[0].row_id;
    a.db.mark_deleted(&[row]).unwrap();
    a.send(&b);
    assert_eq!(b.items().len(), 1);
    let now = Utc::now() + chrono::Duration::days(60);
    assert_eq!(
        b.db.trim_clipboard_history(&Default::default(), now)
            .unwrap(),
        1
    );
    let b = b.restart(2);
    assert!(b.store.pending(other.peer).unwrap().is_empty());
    a.db.restore(&[row]).unwrap();
    a.send(&b);
    assert!(b.items().is_empty());
}

#[test]
fn pinning_discards_only_the_pinned_edit_and_keeps_other_history_shared() {
    let a = Node::new(1, 2);
    let b = Node::new(2, 1);
    a.capture("original on A");
    a.send(&b);
    let item = &b.items()[0];
    let pinned = [(item.row_id, item.id.unwrap())];
    b.db.manage(&pinned, ManagementAction::EditText("local on B".into()))
        .unwrap();
    let other = b.capture("still shared");
    assert_eq!(b.store.pending(b.pair.peer).unwrap().len(), 2);
    b.db.manage(&pinned, ManagementAction::Pin).unwrap();

    let b = b.restart(2);
    assert_eq!(b.store.pending(b.pair.peer).unwrap().len(), 1);
    b.send(&a);
    assert_eq!(a.items().len(), 2);
    let id = b.items()[0].id.unwrap();
    b.db.manage(&[(other, id)], ManagementAction::EditText("updated".into()))
        .unwrap();
    b.send(&a);
    let copy = b.store.copy_refs(b.pair.peer, &[id]).unwrap().unwrap();
    assert_eq!(
        a.store.copy_text(a.pair.peer, &copy).unwrap().as_deref(),
        Some("updated")
    );
    b.db.mark_deleted(&[other]).unwrap();
    b.send(&a);
    assert_eq!(a.items().len(), 1);
    assert_eq!(a.items()[0].search_text, "original on A");
    b.db.restore(&[other]).unwrap();
    b.send(&a);
    assert_eq!(a.items().len(), 2);
    assert!(a.items().iter().any(|item| item.search_text == "updated"));
    assert!(a.store.copy_text(a.pair.peer, &copy).unwrap().is_none());
}

#[test]
fn pinned_copy_keeps_its_body_and_title_after_restart_and_replay() {
    let a = Node::new(1, 2);
    let b = Node::new(2, 1);
    let row = a.capture("saved body");
    let selection = [(row, a.items()[0].id.unwrap())];
    a.db.manage(&selection, ManagementAction::Rename("saved title".into()))
        .unwrap();
    let original = a.store.pending(a.pair.peer).unwrap();
    a.send(&b);
    let item = &b.items()[0];
    let ids = [item.id.unwrap()];
    let copy = b.store.copy_refs(b.pair.peer, &ids).unwrap().unwrap();
    b.db.pin(&[item.row_id]).unwrap();
    let b = b.restart(2);
    assert!(b.store.pending(b.pair.peer).unwrap().is_empty());
    assert!(b.store.copy_refs(b.pair.peer, &ids).unwrap().is_none());
    assert!(b.store.copy_text(b.pair.peer, &copy).unwrap().is_none());
    assert_eq!(a.items()[0].search_text, "saved body");
    a.db.manage(&selection, ManagementAction::EditText("new body".into()))
        .unwrap();
    a.db.manage(&selection, ManagementAction::Rename("new title".into()))
        .unwrap();
    a.send(&b);
    a.db.mark_deleted(&[row]).unwrap();
    a.send(&b);
    a.db.restore(&[row]).unwrap();
    a.send(&b);
    a.db.clear_clipboard_history(None).unwrap();
    a.send(&b);
    b.store.receive(&b.pair, &original).unwrap();
    assert!(b.items().is_empty());
    let reader = DatabaseReader::open(&b.db.database_path()).unwrap();
    let saved = reader.recent_items("library", 10).unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].id, Some(ids[0]));
    assert_eq!(saved[0].search_text, "saved body");
    assert_eq!(saved[0].title, "saved title");
    assert_eq!(
        reader.representations(saved[0].row_id).unwrap(),
        [Representation::plain_text("saved body")]
    );
}

#[test]
fn unavailable_sync_storage_does_not_break_the_local_recorder() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wdrop.sqlite");
    std::fs::write(dir.path().join(FILE), b"broken sidecar").unwrap();
    assert!(Store::enabled(&path).is_err());
    let writer = DatabaseWriter::open(&path).unwrap();
    let row = writer
        .save_clipboard_text("local", None, None)
        .unwrap()
        .unwrap();
    writer.mark_deleted(&[row]).unwrap();
    writer.clear_clipboard_history(None).unwrap();
}

#[test]
fn revoked_receipt_cannot_clear_a_reused_key_and_revision_after_repair() {
    let a = Node::new(1, 2);
    let row = a.capture("before revocation");
    let original = a.store.pending(a.pair.peer).unwrap();
    a.db.mark_deleted(&[row]).unwrap();
    let withdrawn = a.store.pending(a.pair.peer).unwrap();
    a.store.unpair(a.pair.peer).unwrap();
    let fresh = Pair {
        session: Uuid::new_v4(),
        ..a.pair.clone()
    };
    a.store.pair(&fresh).unwrap();

    // Shared keys are peer supplied. The new grant can reuse an old key.
    let mut incoming = original;
    incoming[0].value.as_mut().unwrap().body = Body::Text("new grant".into());
    a.store.receive(&fresh, &incoming).unwrap();
    let item = &a.items()[0];
    a.db.manage(
        &[(item.row_id, item.id.unwrap())],
        ManagementAction::EditText("new edit".into()),
    )
    .unwrap();
    let edit = a.store.pending(fresh.peer).unwrap();
    assert_eq!(edit[0].key, withdrawn[0].key);
    assert_eq!(edit[0].revision, withdrawn[0].revision);
    let receipt = a.store.acknowledge(&a.pair, &withdrawn);
    assert_eq!(a.store.pending(fresh.peer).unwrap().len(), 1);
    assert!(receipt.is_err());
    a.store.acknowledge(&fresh, &edit).unwrap();
    assert!(a.store.pending(fresh.peer).unwrap().is_empty());
}

#[test]
fn revoked_session_cannot_exchange_even_a_copy_only_packet_after_repair() {
    let a = Node::new(1, 2);
    let peer = a.pair.peer;
    a.capture("pending before revoke");
    let ids = [a.items()[0].id.unwrap()];
    let pending = a.store.pending(peer).unwrap();
    let copy = a.store.copy_refs(peer, &ids).unwrap().unwrap();
    assert_eq!(pending.len(), 1);
    assert!(a.store.copy_text(peer, &copy).unwrap().is_some());

    a.store.unpair(peer).unwrap();
    let fresh = Pair {
        session: Uuid::new_v4(),
        ..a.pair.clone()
    };
    a.store.pair(&fresh).unwrap();
    let reopened = Store::open(&a.db.database_path(), [1; 32]).unwrap();
    assert_eq!(reopened.pairs().unwrap(), [fresh.clone()]);
    assert!(reopened.pending(peer).unwrap().is_empty());
    assert!(reopened.copy_refs(peer, &ids).unwrap().is_none());
    assert!(reopened.copy_text(peer, &copy).unwrap().is_none());
    assert!(reopened.receive(&a.pair, &pending).is_err());
    assert!(reopened.receive(&a.pair, &[]).is_err());
    reopened.receive(&fresh, &[]).unwrap();
    assert_eq!(a.items()[0].search_text, "pending before revoke");
}

#[test]
fn stale_grants_and_stale_copy_actions_cannot_affect_a_new_pair() {
    let a = Node::new(1, 2);
    let b = Node::new(2, 1);
    let row = a.capture("shared");
    let old = a.store.pending(a.pair.peer).unwrap();
    a.send(&b);
    let refs = a
        .store
        .copy_refs(a.pair.peer, &[a.items()[0].id.unwrap()])
        .unwrap()
        .unwrap();
    a.db.manage(
        &[(row, a.items()[0].id.unwrap())],
        ManagementAction::EditText("new".into()),
    )
    .unwrap();
    a.send(&b);
    assert!(b.store.copy_text(b.pair.peer, &refs).unwrap().is_none());
    let new_pair = Pair {
        session: Uuid::new_v4(),
        ..b.pair.clone()
    };
    b.store.pair(&new_pair).unwrap();
    assert!(b.store.receive(&b.pair, &old).is_err());
    assert!(b.store.copy_text(b.pair.peer, &refs).unwrap().is_none());
    assert_eq!(b.items()[0].search_text, "new");
}

#[test]
fn uncommitted_or_malformed_batches_do_not_acknowledge_partial_results() {
    let a = Node::new(1, 2);
    let b = Node::new(2, 1);
    a.capture("one");
    a.capture("two");
    let mut changes = a.store.pending(a.pair.peer).unwrap();
    changes[1].revision = 0;
    assert!(b.store.receive(&b.pair, &changes).is_err());
    assert!(b.items().is_empty());
    a.send(&b);
    assert_eq!(b.items().len(), 2);
    a.db.clear_clipboard_history(None).unwrap();
    a.send(&b);
    a.capture("one");
    b.capture("one");
    b.send(&a);
    a.send(&b);
    assert_eq!(a.items().len(), 1);
    assert_eq!(b.items().len(), 1);
}
