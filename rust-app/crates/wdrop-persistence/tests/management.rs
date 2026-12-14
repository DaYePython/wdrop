use rusqlite::{Connection, params};
use std::{
    collections::HashSet,
    fs,
    io::ErrorKind,
    thread,
    time::{Duration, Instant},
};
use tempfile::{TempDir, tempdir};
use uuid::Uuid;
use wdrop_domain::{StorageMode, Zone};
use wdrop_persistence::{
    DatabaseReader, DatabaseWriter, ItemQuery, ItemSummary, ManagementAction::*, PersistenceError,
    QueryScope, Representation,
};

struct Store {
    writer: DatabaseWriter,
    reader: DatabaseReader,
    sql: Connection,
    directory: TempDir,
}

impl Store {
    fn new() -> Self {
        let directory = tempdir().unwrap();
        let path = directory.path().join("wdrop.sqlite");
        Self {
            writer: DatabaseWriter::open(&path).unwrap(),
            reader: DatabaseReader::open(&path).unwrap(),
            sql: Connection::open(&path).unwrap(),
            directory,
        }
    }

    fn rows(&self, scope: QueryScope) -> Vec<ItemSummary> {
        self.reader
            .query_items(&ItemQuery::new(scope, "", 100))
            .unwrap()
            .rows
    }

    fn count(&self, sql: &str) -> i64 {
        self.sql.query_row(sql, [], |row| row.get(0)).unwrap()
    }
}

fn key(item: &ItemSummary) -> (i64, Uuid) {
    (item.row_id, item.id.unwrap())
}

#[test]
fn adding_a_mixed_selection_pins_only_new_library_items_and_preserves_existing_links() {
    let store = Store::new();
    let writer = &store.writer;
    let collection = writer.create_collection("Inbox").unwrap();
    writer.add_text("in library", Some(collection)).unwrap();
    writer.save_clipboard_text("clipboard", None, None).unwrap();
    let source = tempdir().unwrap();
    let file = source.path().join("note.txt");
    fs::write(&file, "on shelf").unwrap();
    writer
        .import_files(&[file], Zone::Shelf, StorageMode::Copy, None)
        .unwrap();
    store
        .sql
        .execute_batch(
            "UPDATE item SET createdAt = '2024-01-01';
         UPDATE item SET addedAt = '2023-01-01' WHERE zone = 'clipboard';
         UPDATE collectionItem SET addedAt = '2024-02-01';",
        )
        .unwrap();

    let rows = store.rows(QueryScope::Zones(vec![
        Zone::Library,
        Zone::Clipboard,
        Zone::Shelf,
    ]));
    let selected: Vec<_> = rows.iter().map(key).collect();
    assert_eq!(selected.len(), 3);
    writer
        .manage(&selected, AddToCollection(collection))
        .unwrap();
    assert_eq!(store.rows(QueryScope::Collection(collection)).len(), 3);
    assert_eq!(store.reader.collections().unwrap()[0].item_count, 3);
    assert_eq!(store.count("SELECT count(*) FROM item WHERE createdAt = '2024-01-01' AND addedAt IS NULL AND title = 'in library'"), 1);
    assert_eq!(store.count("SELECT count(*) FROM item WHERE createdAt > '2024-01-01' AND addedAt IN ('2023-01-01', '2024-01-01')"), 2);
    assert_eq!(
        store.count("SELECT count(*) FROM collectionItem WHERE addedAt = '2024-02-01'"),
        1
    );

    writer
        .manage(&selected[1..], RemoveFromCollection(collection))
        .unwrap();
    assert!(matches!(
        writer.manage(&selected, RemoveFromCollection(collection)),
        Err(PersistenceError::ItemUnavailable)
    ));
    assert_eq!(
        key(&store.rows(QueryScope::Collection(collection))[0]),
        selected[0]
    );
    assert_eq!(store.rows(QueryScope::Zone(Zone::Library)).len(), 3);
}

#[test]
fn a_failed_collection_write_rolls_back_pins_and_earlier_memberships() {
    let store = Store::new();
    let writer = &store.writer;
    writer.save_clipboard_text("one", None, None).unwrap();
    writer.save_clipboard_text("two", None, None).unwrap();
    let before = store.rows(QueryScope::Zone(Zone::Clipboard));
    let selected: Vec<_> = before.iter().map(key).collect();
    let collection = writer.create_collection("Inbox").unwrap();
    store
        .sql
        .execute_batch(
            "UPDATE itemCollection SET lastUsedAt = '2022-01-01';
         CREATE TRIGGER fail_second BEFORE INSERT ON collectionItem
         WHEN EXISTS(SELECT 1 FROM collectionItem)
         BEGIN SELECT RAISE(ABORT, 'second membership rejected'); END;",
        )
        .unwrap();
    assert!(matches!(
        writer.manage(&selected, AddToCollection(collection)),
        Err(PersistenceError::Sqlite(_))
    ));
    assert_eq!(store.rows(QueryScope::Zone(Zone::Clipboard)), before);
    assert_eq!(store.count("SELECT count(*) FROM collectionItem"), 0);
    assert_eq!(
        store.count("SELECT count(*) FROM itemCollection WHERE lastUsedAt = '2022-01-01'"),
        1
    );
    writer.delete_collection(collection).unwrap();
    assert!(matches!(
        writer.manage(&selected, AddToCollection(collection)),
        Err(PersistenceError::CollectionUnavailable)
    ));
    assert_eq!(store.rows(QueryScope::Zone(Zone::Clipboard)), before);
}

#[test]
fn reused_row_ids_and_mixed_deletion_states_reject_the_entire_selection() {
    let store = Store::new();
    let writer = &store.writer;
    writer.add_text("keep", None).unwrap();
    let keep = key(&store.rows(QueryScope::Zone(Zone::Library))[0]);
    writer.add_text("remove", None).unwrap();
    let old = key(&store.reader.search_items("library", "remove", 1).unwrap()[0]);
    writer.manage(&[old], Delete).unwrap();
    for action in [
        Pin,
        Delete,
        Restore,
        DeletePermanently,
        SetSensitive(true),
        SetCategory(None),
    ] {
        assert!(matches!(
            writer.manage(&[keep, old], action),
            Err(PersistenceError::ItemUnavailable)
        ));
    }
    assert_eq!(key(&store.rows(QueryScope::RecentlyDeleted)[0]), old);
    writer.manage(&[old], DeletePermanently).unwrap();
    assert!(store.reader.representations(old.0).unwrap().is_empty());
    assert_eq!(writer.add_text("replacement", None).unwrap(), old.0);
    let before = store.rows(QueryScope::Zone(Zone::Library));
    assert!(matches!(
        writer.manage(&[keep, old], Delete),
        Err(PersistenceError::ItemUnavailable)
    ));
    assert!(matches!(
        writer.manage(&[keep, (keep.0, old.1)], Delete),
        Err(PersistenceError::ItemUnavailable)
    ));
    assert_eq!(store.rows(QueryScope::Zone(Zone::Library)), before);
    writer.save_clipboard_text("undo only", None, None).unwrap();
    let clipboard = key(&store.rows(QueryScope::Zone(Zone::Clipboard))[0]);
    writer.manage(&[clipboard], Delete).unwrap();
    assert!(store.rows(QueryScope::RecentlyDeleted).is_empty());
    for action in [Restore, DeletePermanently, Rename("stale".into())] {
        assert!(matches!(
            writer.manage(&[clipboard], action),
            Err(PersistenceError::ItemUnavailable)
        ));
    }
}

#[test]
fn rename_is_searchable_and_manual_sensitivity_survives_recapture() {
    let store = Store::new();
    let writer = &store.writer;
    let body = "original clipboard contents";
    writer.save_clipboard_text(body, None, None).unwrap();
    let item = key(&store.rows(QueryScope::Zone(Zone::Clipboard))[0]);
    writer.manage(&[item], Rename(body.into())).unwrap();
    assert!(!store.rows(QueryScope::Zone(Zone::Clipboard))[0].is_renamed);
    assert!(writer.manage(&[item], Rename(" \n".into())).is_err());
    writer
        .manage(&[item], Rename("  Project notes  ".into()))
        .unwrap();
    writer.manage(&[item], SetSensitive(true)).unwrap();
    assert_eq!(
        writer
            .save_clipboard_text(body, Some("editor"), None)
            .unwrap(),
        Some(item.0)
    );
    let renamed = &store
        .reader
        .search_items("clipboard", "Project notes", 1)
        .unwrap()[0];
    assert_eq!(renamed.title, "Project notes");
    assert!(renamed.is_renamed && renamed.is_sensitive);
    assert_eq!(
        store.reader.representations(item.0).unwrap(),
        [Representation::plain_text(body)]
    );
    writer.manage(&[item], SetSensitive(false)).unwrap();
    assert_eq!(
        store.count("SELECT count(*) FROM item WHERE sensitivityOverride = 0 AND isSensitive = 0"),
        1
    );
    writer.add_text("other", None).unwrap();
    let other = key(&store.rows(QueryScope::Zone(Zone::Library))[0]);
    assert!(
        writer
            .manage(&[item, other], Rename("both".into()))
            .is_err()
    );
    assert_eq!(
        store.rows(QueryScope::Zone(Zone::Clipboard))[0].title,
        "Project notes"
    );
}

#[test]
fn manual_category_including_none_overrides_queued_classification_for_every_member() {
    let store = Store::new();
    let writer = &store.writer;
    let files = tempdir().unwrap();
    let paths = [
        files.path().join("first.txt"),
        files.path().join("second.txt"),
    ];
    writer
        .save_clipboard_files(&paths, Some("editor"), Some("Editor"))
        .unwrap();
    let stack = key(&store.rows(QueryScope::Zone(Zone::Clipboard))[0]);
    store
        .sql
        .execute_batch(
            "UPDATE item SET category = 'old', categorySource = 'jev', categoryConfidence = 0.9,
             categoryModel = 'model', categorySuggestion = 'suggested',
             classificationRequest = 'pending', classificationForcesRequest = 1;",
        )
        .unwrap();
    for choice in [Some("project_notes".to_owned()), None] {
        writer
            .manage(&[stack], SetCategory(choice.clone()))
            .unwrap();
        let parent = &store.rows(QueryScope::Zone(Zone::Clipboard))[0];
        assert_eq!(parent.category, choice);
        let members = store.reader.stack_members(stack.0).unwrap();
        assert_eq!(members.len(), 2);
        assert!(members.iter().all(|item| item.category == choice));
        assert_eq!(store.count(
            "SELECT count(*) FROM item WHERE categorySource = 'manual' AND classifiedAt IS NOT NULL
             AND categoryConfidence IS NULL AND categoryModel IS NULL AND categorySuggestion IS NULL
             AND classificationRequest IS NULL AND classificationForcesRequest = 0
             AND sourceApp = 'editor' AND sourceAppName = 'Editor'",
        ), 3);
    }
}

#[test]
fn reference_stack_keeps_labels_members_and_files_through_the_management_lifecycle() {
    let store = Store::new();
    let writer = &store.writer;
    let source = tempdir().unwrap();
    let paths = [source.path().join("a.txt"), source.path().join("b.txt")];
    for path in &paths {
        fs::write(path, b"source").unwrap();
    }
    let row_id = writer
        .import_files(&paths, Zone::Shelf, StorageMode::Reference, None)
        .unwrap();
    let stack = key(&store.rows(QueryScope::Zone(Zone::Shelf))[0]);
    let members = store.reader.stack_members(row_id).unwrap();
    let original_paths = store.reader.file_paths(row_id).unwrap();
    let collection = writer.create_collection("Folder").unwrap();
    writer.manage(&[stack], Rename("My label".into())).unwrap();
    assert!(writer.manage(&[key(&members[0])], Pin).is_err());
    writer.manage(&[stack], Pin).unwrap();
    writer
        .manage(&[stack], AddToCollection(collection))
        .unwrap();
    assert_eq!(
        store.count("SELECT count(*) FROM item WHERE zone = 'library' AND storage = 'reference'"),
        3
    );
    assert_eq!(store.count("SELECT count(*) FROM collectionItem"), 1);
    assert_eq!(store.reader.stack_members(row_id).unwrap(), members);
    writer.manage(&[stack], Delete).unwrap();
    assert_eq!(
        store.count("SELECT count(*) FROM item WHERE deletedAt IS NOT NULL"),
        3
    );
    assert_eq!(store.reader.collections().unwrap()[0].item_count, 0);
    assert_eq!(key(&store.rows(QueryScope::RecentlyDeleted)[0]), stack);
    writer.manage(&[stack], Restore).unwrap();
    assert_eq!(
        store.rows(QueryScope::Collection(collection))[0].title,
        "My label"
    );
    assert_eq!(store.reader.stack_members(row_id).unwrap(), members);
    assert_eq!(store.reader.file_paths(row_id).unwrap(), original_paths);
    writer.manage(&[stack], Delete).unwrap();
    writer.manage(&[stack], DeletePermanently).unwrap();
    assert_eq!(store.count("SELECT count(*) FROM item"), 0);
    assert_eq!(store.count("SELECT count(*) FROM collectionItem"), 0);
    for path in &paths {
        assert_eq!(fs::read(path).unwrap(), b"source");
    }
}

#[test]
fn destructive_actions_guard_moved_files_and_inconsistent_children_before_cascade() {
    let store = Store::new();
    let writer = &store.writer;
    let source = tempdir().unwrap();
    let paths = [source.path().join("a.txt"), source.path().join("b.txt")];
    for path in &paths {
        fs::write(path, b"preserve this").unwrap();
    }
    writer
        .import_files(&paths, Zone::Library, StorageMode::Copy, None)
        .unwrap();
    let stack = key(&store.rows(QueryScope::Zone(Zone::Library))[0]);
    let member = store.reader.stack_members(stack.0).unwrap()[0].row_id;
    writer.add_text("ordinary", None).unwrap();
    let note = key(&store.reader.search_items("library", "ordinary", 1).unwrap()[0]);
    // Model an imported moved row using a copy, so the fixture keeps its originals.
    store
        .sql
        .execute(
            "UPDATE item SET storage = 'moved', originalPath = lastKnownPath WHERE rowID = ?",
            [member],
        )
        .unwrap();
    let selected = [note, stack];
    let error = writer.manage(&selected, Delete).unwrap_err();
    assert!(
        matches!(error, PersistenceError::Io(ref e) if e.kind() == ErrorKind::Unsupported && e.to_string().contains("moved"))
    );
    assert_eq!(
        store.count("SELECT count(*) FROM item WHERE deletedAt IS NULL"),
        4
    );
    store
        .sql
        .execute(
            "UPDATE item SET deletedAt = '2026-01-01' WHERE rowID != ?",
            [member],
        )
        .unwrap();
    assert!(matches!(
        writer.manage(&selected, DeletePermanently),
        Err(PersistenceError::ItemUnavailable)
    ));
    store
        .sql
        .execute(
            "UPDATE item SET deletedAt = '2026-01-01' WHERE rowID = ?",
            [member],
        )
        .unwrap();
    assert!(
        matches!(writer.manage(&selected, DeletePermanently), Err(PersistenceError::Io(e)) if e.kind() == ErrorKind::Unsupported)
    );
    writer.manage(&selected, Restore).unwrap();
    assert_eq!(store.rows(QueryScope::Zone(Zone::Library)).len(), 2);
    for file in store.reader.file_paths(stack.0).unwrap() {
        assert_eq!(fs::read(file).unwrap(), b"preserve this");
    }
}

#[test]
fn collection_colors_follow_edits_and_are_optional_on_legacy_schemas() {
    let store = Store::new();
    let collection = store.writer.create_collection("Empty").unwrap();
    assert_eq!(
        store.reader.collection_colors().unwrap()[&collection],
        "blue"
    );
    store
        .writer
        .update_collection(collection, "Updated", "teal")
        .unwrap();
    assert_eq!(
        store.reader.collection_colors().unwrap()[&collection],
        "teal"
    );
    store.writer.delete_collection(collection).unwrap();
    assert!(store.reader.collection_colors().unwrap().is_empty());

    let directory = tempdir().unwrap();
    let path = directory.path().join("legacy.sqlite");
    let sql = Connection::open(&path).unwrap();
    sql.execute_batch("CREATE TABLE item (rowID INTEGER PRIMARY KEY, zone TEXT, deletedAt TEXT);")
        .unwrap();
    assert!(
        DatabaseReader::open(&path)
            .unwrap()
            .collection_colors()
            .unwrap()
            .is_empty()
    );
    sql.execute_batch(
        "CREATE TABLE itemCollection (rowID INTEGER PRIMARY KEY, id BLOB, name TEXT);
         CREATE TABLE collectionItem (collectionRowID INTEGER, itemRowID INTEGER);",
    )
    .unwrap();
    sql.execute(
        "INSERT INTO itemCollection(id, name) VALUES (?, ?)",
        params![collection.as_bytes(), "Legacy"],
    )
    .unwrap();
    let reader = DatabaseReader::open(&path).unwrap();
    assert_eq!(reader.collections().unwrap()[0].id, collection);
    assert!(reader.collection_colors().unwrap().is_empty());
}

#[test]
fn editing_reclassifies_text_updates_search_and_exports_the_complete_original_bytes() {
    let store = Store::new();
    let writer = &store.writer;
    writer
        .save_clipboard_text("oldbody", Some("editor"), Some("Editor"))
        .unwrap();
    let item = key(&store.rows(QueryScope::Zone(Zone::Clipboard))[0]);
    let url = "https://example.com/path";
    writer.manage(&[item], EditText(url.into())).unwrap();
    let link = &store.rows(QueryScope::Zone(Zone::Clipboard))[0];
    assert_eq!(link.kind, "link");
    assert_eq!(link.title, url);
    assert!(
        store
            .reader
            .search_items("clipboard", "oldbody", 10)
            .unwrap()
            .is_empty()
    );
    store
        .sql
        .execute(
            "UPDATE item SET linkFetchedAt = '2025-01-02', title = 'Fetched title'",
            [],
        )
        .unwrap();
    writer.manage(&[item], EditText("#abC".into())).unwrap();
    let color = &store.rows(QueryScope::Zone(Zone::Clipboard))[0];
    assert_eq!(color.kind, "color");
    assert_eq!(color.title, "#ABC");
    assert_eq!(
        store.count("SELECT count(*) FROM item WHERE linkFetchedAt IS NULL"),
        1
    );
    assert_eq!(
        store.reader.representations(item.0).unwrap(),
        [Representation::plain_text("#abC")]
    );

    writer.manage(&[item], Rename("手动标题".into())).unwrap();
    writer
        .manage(&[item], SetCategory(Some("notes".into())))
        .unwrap();
    let full = format!(
        "  introductory line\n{}findme\n{}  ",
        "🦀".repeat(1200),
        "z".repeat(100_000)
    );
    writer.manage(&[item], EditText(full.clone())).unwrap();
    let rows = store
        .reader
        .search_items("clipboard", "findme", 10)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(key(&rows[0]), item);
    assert_eq!(rows[0].kind, "text");
    assert!(rows[0].is_text_truncated && rows[0].is_renamed);
    assert_eq!(rows[0].title, "手动标题");
    assert_eq!(rows[0].category.as_deref(), Some("notes"));
    assert_eq!(rows[0].source_app.as_deref(), Some("editor"));
    assert_eq!(rows[0].text_character_count, 100_000);
    assert_eq!(
        store.count("SELECT totalBytes FROM itemRepSize"),
        full.len() as i64
    );
    let outbox = tempdir().unwrap();
    for plain_text in [false, true] {
        let exported = store
            .reader
            .clipboard_export(&rows, plain_text, outbox.path())
            .unwrap();
        assert_eq!(exported.formats, [Representation::plain_text(&full)]);
    }
    assert_eq!(
        writer.save_clipboard_text(&full, None, None).unwrap(),
        Some(item.0)
    );
    assert_eq!(
        store.count("SELECT count(*) FROM item WHERE categorySource = 'manual'"),
        1
    );
}

#[test]
fn edits_recompute_sensitivity_honor_overrides_and_roll_back_format_failures() {
    let store = Store::new();
    let writer = &store.writer;
    writer.add_text("contents", None).unwrap();
    let item = key(&store.rows(QueryScope::Zone(Zone::Library))[0]);
    let sensitive = format!("4{}", "1".repeat(15));
    writer.manage(&[item], EditText(sensitive.clone())).unwrap();
    assert!(store.rows(QueryScope::Zone(Zone::Library))[0].is_sensitive);
    writer.manage(&[item], EditText("ordinary".into())).unwrap();
    assert!(!store.rows(QueryScope::Zone(Zone::Library))[0].is_sensitive);
    writer.manage(&[item], SetSensitive(false)).unwrap();
    writer.manage(&[item], EditText(sensitive.clone())).unwrap();
    let before = store.rows(QueryScope::Zone(Zone::Library));
    assert!(!before[0].is_sensitive);
    store
        .sql
        .execute_batch(
            "CREATE TRIGGER reject_formats BEFORE INSERT ON representation
         BEGIN SELECT RAISE(ABORT, 'format rejected'); END;",
        )
        .unwrap();
    assert!(matches!(
        writer.manage(&[item], EditText("another note".into())),
        Err(PersistenceError::Sqlite(_))
    ));
    assert_eq!(store.rows(QueryScope::Zone(Zone::Library)), before);
    assert_eq!(
        store.reader.representations(item.0).unwrap(),
        [Representation::plain_text(&sensitive)]
    );
}

#[test]
fn an_identical_edit_keeps_extra_formats_and_the_fetched_link_title() {
    let store = Store::new();
    let url = "https://example.com/article";
    let formats = [
        Representation::plain_text(url),
        Representation {
            item_index: 0,
            type_id: "public.url".into(),
            data: url.as_bytes().to_vec(),
        },
    ];
    store.writer.save_clipboard(&formats, None, None).unwrap();
    store
        .sql
        .execute(
            "UPDATE item SET title = 'Fetched title', linkFetchedAt = '2026-12-14'",
            [],
        )
        .unwrap();
    let before = store.rows(QueryScope::Zone(Zone::Clipboard));
    let item = key(&before[0]);
    store.writer.manage(&[item], EditText(url.into())).unwrap();
    assert_eq!(store.reader.representations(item.0).unwrap(), formats);
    assert_eq!(store.rows(QueryScope::Zone(Zone::Clipboard)), before);
    assert_eq!(
        store.count("SELECT count(*) FROM item WHERE linkFetchedAt IS NOT NULL"),
        1
    );
}

#[test]
fn edit_rejects_empty_multi_item_and_incompatible_sources() {
    let store = Store::new();
    let writer = &store.writer;
    writer.add_text("first", None).unwrap();
    writer.add_text("second", None).unwrap();
    let before = store.rows(QueryScope::Zone(Zone::Library));
    let item = key(&before[0]);
    assert!(writer.manage(&[item], EditText(" \n\t".into())).is_err());
    assert!(
        writer
            .manage(&[item, key(&before[1])], EditText("multi".into()))
            .is_err()
    );
    assert_eq!(store.rows(QueryScope::Zone(Zone::Library)), before);
    let formats = store.reader.representations(item.0).unwrap();
    for change in [
        "kind = 'richText'",
        "kind = 'image'",
        "kind = 'text', isPreviewOnly = 1",
        "isPreviewOnly = 0, zone = 'shelf'",
        "zone = 'library', blobHash = 'file'",
        "blobHash = NULL, storage = 'reference'",
        "storage = 'copy', isStack = 1",
        "isStack = 0, deletedAt = '2026-01-01'",
    ] {
        store
            .sql
            .execute(
                &format!("UPDATE item SET {change} WHERE rowID = ?"),
                [item.0],
            )
            .unwrap();
        assert!(
            matches!(
                writer.manage(&[item], EditText("invalid".into())),
                Err(PersistenceError::ItemUnavailable)
            ),
            "{change}"
        );
        assert_eq!(store.reader.representations(item.0).unwrap(), formats);
    }
}

#[test]
fn conversion_copies_the_whole_stack_and_keeps_existing_library_references() {
    let store = Store::new();
    let writer = &store.writer;
    let source = tempdir().unwrap();
    let first = source.path().join("a.txt");
    let second = source.path().join("b.txt");
    fs::write(&first, b"one").unwrap();
    fs::write(&second, b"second").unwrap();
    writer
        .import_files(
            std::slice::from_ref(&first),
            Zone::Library,
            StorageMode::Reference,
            None,
        )
        .unwrap();
    let existing = key(&store.rows(QueryScope::Zone(Zone::Library))[0]);
    writer
        .save_clipboard_files(&[first.clone(), second.clone()], None, None)
        .unwrap();
    let stack = key(&store.rows(QueryScope::Zone(Zone::Clipboard))[0]);
    let members = store.reader.stack_members(stack.0).unwrap();
    let collection = writer.create_collection("Project").unwrap();
    writer.manage(&[stack], Rename("Kept name".into())).unwrap();
    writer
        .manage_with_policy(&[existing, stack], AddToCollection(collection), true)
        .unwrap();

    let rows = store.rows(QueryScope::Collection(collection));
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .any(|row| key(row) == existing && row.storage == StorageMode::Reference)
    );
    let pinned = rows.iter().find(|row| key(row) == stack).unwrap();
    assert_eq!(pinned.title, "Kept name");
    assert_eq!(pinned.storage, StorageMode::Copy);
    assert_eq!(pinned.byte_size, Some(9));
    let copies = store.reader.stack_members(stack.0).unwrap();
    assert_eq!(copies.len(), 2);
    for (before, after) in members.iter().zip(copies) {
        assert_eq!(key(before), key(&after));
        assert_eq!(after.created_at, before.created_at);
        assert_eq!(after.storage, StorageMode::Copy);
    }
    assert_eq!(store.count("SELECT count(*) FROM item WHERE blobHash IS NOT NULL AND bookmark IS NULL AND health IS NULL"), 2);
    assert_eq!(fs::read(&first).unwrap(), b"one");
    assert_eq!(fs::read(&second).unwrap(), b"second");
    fs::write(&first, b"changed").unwrap();
    let exported = store.reader.file_paths(stack.0).unwrap();
    assert_eq!(fs::read(&exported[0]).unwrap(), b"one");
    assert_eq!(fs::read(&exported[1]).unwrap(), b"second");
    assert_eq!(
        fs::read(&store.reader.file_paths(existing.0).unwrap()[0]).unwrap(),
        b"changed"
    );
}

#[test]
fn missing_member_keeps_its_stack_as_references_while_another_pin_converts() {
    let store = Store::new();
    let source = tempdir().unwrap();
    let file = source.path().join("present.txt");
    fs::write(&file, "available").unwrap();
    let writer = &store.writer;
    let stack = writer
        .save_clipboard_files(
            &[file.clone(), source.path().join("absent.txt")],
            None,
            None,
        )
        .unwrap();
    let single = writer
        .save_clipboard_files(std::slice::from_ref(&file), None, None)
        .unwrap();
    let rows = store.rows(QueryScope::Zone(Zone::Clipboard));
    let selected: Vec<_> = rows.iter().map(key).collect();
    writer.manage_with_policy(&selected, Pin, true).unwrap();
    let pinned = store.rows(QueryScope::Zone(Zone::Library));
    assert_eq!(pinned.len(), 2);
    assert!(
        pinned
            .iter()
            .any(|row| row.row_id == single && row.storage == StorageMode::Copy)
    );
    assert!(
        pinned
            .iter()
            .any(|row| row.row_id == stack && row.storage == StorageMode::Reference)
    );
    let members = store.reader.stack_members(stack).unwrap();
    assert_eq!(members.len(), 2);
    assert!(
        members
            .iter()
            .all(|row| row.storage == StorageMode::Reference)
    );
    assert_eq!(fs::read(&file).unwrap(), b"available");
}

#[test]
fn failed_conversion_removes_new_blobs_and_keeps_preexisting_copies_and_sources() {
    let store = Store::new();
    let source = tempdir().unwrap();
    let shared = source.path().join("shared.txt");
    let new = source.path().join("new.txt");
    fs::write(&shared, b"already stored").unwrap();
    fs::write(&new, b"new").unwrap();
    let writer = &store.writer;
    let copy = writer
        .import_files(
            std::slice::from_ref(&shared),
            Zone::Library,
            StorageMode::Copy,
            None,
        )
        .unwrap();
    writer
        .import_files(
            &[shared.clone(), new.clone()],
            Zone::Shelf,
            StorageMode::Reference,
            None,
        )
        .unwrap();
    let stack = key(&store.rows(QueryScope::Zone(Zone::Shelf))[0]);
    let members = store.reader.stack_members(stack.0).unwrap();
    let collection = writer.create_collection("Failure").unwrap();
    store
        .sql
        .execute_batch(
            "CREATE TRIGGER reject_collection BEFORE INSERT ON collectionItem
         BEGIN SELECT RAISE(ABORT, 'collection rejected'); END;",
        )
        .unwrap();
    assert!(matches!(
        writer.manage_with_policy(&[stack], AddToCollection(collection), true),
        Err(PersistenceError::Sqlite(_))
    ));
    assert_eq!(store.reader.stack_members(stack.0).unwrap(), members);
    assert_eq!(key(&store.rows(QueryScope::Zone(Zone::Shelf))[0]), stack);
    assert_eq!(
        fs::read(&store.reader.file_paths(copy).unwrap()[0]).unwrap(),
        b"already stored"
    );
    assert_eq!(fs::read(shared).unwrap(), b"already stored");
    assert_eq!(fs::read(new).unwrap(), b"new");
    let stored = fs::read_dir(store.directory.path().join("blobs"))
        .unwrap()
        .map(|entry| fs::read_dir(entry.unwrap().path()).unwrap().count())
        .sum::<usize>();
    assert_eq!(stored, 1);
}

#[test]
fn a_reference_changed_by_another_writer_during_staging_cancels_the_pin() {
    let mut store = Store::new();
    let source = tempdir().unwrap();
    let old = source.path().join("old.txt");
    let new = source.path().join("new.txt");
    fs::write(&old, b"original").unwrap();
    fs::write(&new, b"replacement").unwrap();
    store
        .writer
        .save_clipboard_files(&[old], None, None)
        .unwrap();
    let item = key(&store.rows(QueryScope::Zone(Zone::Clipboard))[0]);

    // WAL lets conversion read the committed path. Its write must wait for this change.
    let other = store.sql.unchecked_transaction().unwrap();
    other
        .execute(
            "UPDATE item SET bookmark = NULL, lastKnownPath = ? WHERE rowID = ?",
            params![new.to_str().unwrap(), item.0],
        )
        .unwrap();
    let staging = store.directory.path().join("blobs/.staging");
    let writer = &mut store.writer;
    thread::scope(|scope| {
        let pin = scope.spawn(move || writer.manage_with_policy(&[item], Pin, true));
        let deadline = Instant::now() + Duration::from_secs(3);
        while !staging.exists() && !pin.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        other.commit().unwrap();
        assert!(staging.exists());
        assert!(matches!(
            pin.join().unwrap(),
            Err(PersistenceError::ItemUnavailable)
        ));
    });
    assert_eq!(fs::read_dir(staging).unwrap().count(), 0);
    assert_eq!(key(&store.rows(QueryScope::Zone(Zone::Clipboard))[0]), item);
    assert_eq!(store.reader.file_paths(item.0).unwrap(), [new]);
}

#[test]
fn preflight_validates_identities_and_skips_library_copies_and_local_references() {
    let store = Store::new();
    let writer = &store.writer;
    let source = tempdir().unwrap();
    let file = source.path().join("local.bin");
    fs::write(&file, [1_u8; 8192]).unwrap();
    let files = std::slice::from_ref(&file);
    writer
        .import_files(files, Zone::Library, StorageMode::Reference, None)
        .unwrap();
    writer
        .import_files(files, Zone::Shelf, StorageMode::Copy, None)
        .unwrap();
    writer.save_clipboard_files(files, None, None).unwrap();
    let rows = store.rows(QueryScope::Zones(vec![
        Zone::Library,
        Zone::Clipboard,
        Zone::Shelf,
    ]));
    let selected: Vec<_> = rows.iter().map(key).collect();
    assert_eq!(selected.len(), 3);
    let before = store.reader.data_version().unwrap();
    #[cfg(unix)]
    assert!(
        writer
            .pin_confirmation_sizes(&selected, 1)
            .unwrap()
            .is_empty()
    );
    assert!(
        writer
            .pin_confirmation_sizes(&selected, i64::MAX)
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.reader.data_version().unwrap(), before);
    let stale = (selected[0].0, selected[1].1);
    assert!(matches!(
        writer.pin_confirmation_sizes(&[selected[0], stale], 0),
        Err(PersistenceError::ItemUnavailable)
    ));
    writer.manage(&selected[..1], Delete).unwrap();
    assert!(matches!(
        writer.pin_confirmation_sizes(&selected, 0),
        Err(PersistenceError::ItemUnavailable)
    ));
}

#[test]
fn creating_a_collection_applies_each_pin_decision_to_its_whole_root() {
    let store = Store::new();
    let source = tempdir().unwrap();
    let first = source.path().join("first.txt");
    let second = source.path().join("second.txt");
    fs::write(&first, b"original").unwrap();
    fs::write(&second, b"second").unwrap();
    let writer = &store.writer;
    let old = writer.create_collection("First").unwrap();
    writer.add_text("library", Some(old)).unwrap();
    let library = key(&store.rows(QueryScope::Zone(Zone::Library))[0]);
    writer
        .import_files(
            &[first.clone(), second.clone()],
            Zone::Shelf,
            StorageMode::Reference,
            None,
        )
        .unwrap();
    let stack = key(&store.rows(QueryScope::Zone(Zone::Shelf))[0]);
    writer
        .save_clipboard_files(std::slice::from_ref(&first), None, None)
        .unwrap();
    let keep = key(&store.rows(QueryScope::Zone(Zone::Clipboard))[0]);
    let selected = [stack, keep, library, stack];
    let convert = HashSet::from([stack.0, library.0]);
    writer
        .manage_with_copies(
            &selected,
            AddToNewCollection("  New project  ".into()),
            &convert,
        )
        .unwrap();

    let collections = store.reader.collections().unwrap();
    assert_eq!(collections.len(), 2);
    let new = collections
        .iter()
        .find(|c| c.name == "New project")
        .unwrap();
    assert_eq!(new.item_count, 3);
    assert_eq!(store.reader.collection_colors().unwrap()[&new.id], "orange");
    assert_eq!(key(&store.rows(QueryScope::Collection(old))[0]), library);
    let added = store.rows(QueryScope::Collection(new.id));
    assert!(
        added
            .iter()
            .any(|item| key(item) == keep && item.storage == StorageMode::Reference)
    );
    assert!(
        added
            .iter()
            .any(|item| key(item) == stack && item.storage == StorageMode::Copy)
    );
    let children = store.reader.stack_members(stack.0).unwrap();
    assert_eq!(children.len(), 2);
    assert!(
        children
            .iter()
            .all(|item| item.storage == StorageMode::Copy)
    );
    fs::write(first, b"updated").unwrap();
    assert_eq!(
        fs::read(&store.reader.file_paths(stack.0).unwrap()[0]).unwrap(),
        b"original"
    );
    assert_eq!(
        fs::read(&store.reader.file_paths(keep.0).unwrap()[0]).unwrap(),
        b"updated"
    );
}

#[test]
fn new_collection_rolls_back_on_stale_selection_or_failed_membership_and_can_retry() {
    let store = Store::new();
    let writer = &store.writer;
    let source = tempdir().unwrap();
    let file = source.path().join("source.txt");
    fs::write(&file, b"data").unwrap();
    writer
        .save_clipboard_files(std::slice::from_ref(&file), None, None)
        .unwrap();
    writer.save_clipboard_text("note", None, None).unwrap();
    let before = store.rows(QueryScope::Zone(Zone::Clipboard));
    let selected: Vec<_> = before.iter().map(key).collect();
    let action = AddToNewCollection("Project".into());
    assert!(writer.manage(&[], action.clone()).is_err());
    assert!(
        writer
            .manage(&selected, AddToNewCollection("  \n".into()))
            .is_err()
    );
    let stale = (selected[1].0, Uuid::new_v4());
    assert!(
        writer
            .manage_with_policy(&[selected[0], stale], action.clone(), true)
            .is_err()
    );
    assert!(store.reader.collections().unwrap().is_empty());
    store
        .sql
        .execute_batch(
            "CREATE TRIGGER reject_second BEFORE INSERT ON collectionItem
         WHEN EXISTS (SELECT 1 FROM collectionItem)
         BEGIN SELECT RAISE(ABORT, 'second link rejected'); END;",
        )
        .unwrap();
    assert!(matches!(
        writer.manage_with_policy(&selected, action.clone(), true),
        Err(PersistenceError::Sqlite(_))
    ));
    assert_eq!(store.rows(QueryScope::Zone(Zone::Clipboard)), before);
    assert!(store.reader.collections().unwrap().is_empty());
    assert_eq!(store.count("SELECT count(*) FROM collectionItem"), 0);
    for prefix in fs::read_dir(store.directory.path().join("blobs")).unwrap() {
        assert_eq!(fs::read_dir(prefix.unwrap().path()).unwrap().count(), 0);
    }
    store
        .sql
        .execute_batch("DROP TRIGGER reject_second;")
        .unwrap();
    writer.manage_with_policy(&selected, action, true).unwrap();
    let collections = store.reader.collections().unwrap();
    assert_eq!(collections.len(), 1);
    assert_eq!(collections[0].item_count, 2);
    assert_eq!(
        store.reader.collection_colors().unwrap()[&collections[0].id],
        "blue"
    );
    assert_eq!(fs::read(file).unwrap(), b"data");
}
