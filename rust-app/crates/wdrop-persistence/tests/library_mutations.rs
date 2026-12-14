use std::fs;
use tempfile::tempdir;
use uuid::Uuid;
use wdrop_domain::{StorageMode, Zone};
use wdrop_persistence::{DatabaseReader, DatabaseWriter, ItemQuery, ItemSummary, QueryScope};

fn key(item: &ItemSummary) -> (i64, Uuid) {
    (item.row_id, item.id.unwrap())
}

fn rows(reader: &DatabaseReader, scope: QueryScope) -> Vec<ItemSummary> {
    reader
        .query_items(&ItemQuery::new(scope, "", 100))
        .unwrap()
        .rows
}

#[test]
fn selecting_the_stack_and_a_member_deletes_and_restores_one_ordered_stack() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&db).unwrap();
    let reader = DatabaseReader::open(&db).unwrap();
    let source = tempdir().unwrap();
    let files = ["second", "first"].map(|name| source.path().join(name));
    for path in &files {
        fs::write(path, path.file_name().unwrap().as_encoded_bytes()).unwrap();
    }
    let collection = writer.create_collection("Folder").unwrap();
    let stack = writer
        .import_files(&files, Zone::Library, StorageMode::Copy, Some(collection))
        .unwrap();
    let before = reader.stack_members(stack).unwrap();
    writer.mark_deleted(&[before[0].row_id, stack]).unwrap();
    let deleted = rows(&reader, QueryScope::RecentlyDeleted);
    assert_eq!(deleted.len(), 1);
    assert_eq!(deleted[0].row_id, stack);
    writer.restore(&[stack]).unwrap();
    assert_eq!(reader.stack_members(stack).unwrap(), before);
    assert_eq!(rows(&reader, QueryScope::Collection(collection)).len(), 1);
    let exported = reader.file_paths(stack).unwrap();
    assert_eq!(fs::read(&exported[0]).unwrap(), b"second");
    assert_eq!(fs::read(&exported[1]).unwrap(), b"first");
}

#[test]
fn expanded_member_edits_and_undo_preserve_stack_identity_order_and_collections() {
    use wdrop_persistence::LibraryMutation::*;
    let dir = tempdir().unwrap();
    let db = dir.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&db).unwrap();
    let reader = DatabaseReader::open(&db).unwrap();
    let source = tempdir().unwrap();
    let files = ["b.txt", "a.txt"].map(|name| source.path().join(name));
    for path in &files {
        fs::write(path, b"contents").unwrap();
    }
    let collection = writer.create_collection("Folder").unwrap();
    writer
        .import_files(&files, Zone::Library, StorageMode::Copy, Some(collection))
        .unwrap();
    let parent = key(&rows(&reader, QueryScope::Collection(collection))[0]);
    let members = reader.expand_stack(parent).unwrap();
    let ids: Vec<_> = members.iter().map(key).collect();
    writer
        .mutate_library(&[parent], Rename("Bundle".into()))
        .unwrap();
    writer
        .mutate_library(&ids[..1], Rename("Manual".into()))
        .unwrap();
    assert_eq!(
        key(&reader.search_items("library", "Manual", 10).unwrap()[0]),
        parent
    );
    let undo = writer.mutate_library(&ids, Delete).unwrap();
    assert_eq!(rows(&reader, QueryScope::RecentlyDeleted).len(), 2);
    assert!(reader.expand_stack(parent).is_err());
    writer.undo_library_mutation(undo).unwrap();
    let restored = &rows(&reader, QueryScope::Collection(collection))[0];
    assert_eq!(restored.title, "Bundle");
    assert_eq!(restored.id, Some(parent.1));
    let children = reader.expand_stack(key(restored)).unwrap();
    assert_eq!(children.iter().map(key).collect::<Vec<_>>(), ids);
    assert_eq!(children[0].title, "Manual");
    assert_eq!(
        fs::read(&reader.file_paths(restored.row_id).unwrap()[0]).unwrap(),
        b"contents"
    );
    writer.mutate_library(&ids[..1], Delete).unwrap();
    writer.mutate_library(&ids[..1], Restore).unwrap();
    assert_eq!(rows(&reader, QueryScope::Collection(collection)).len(), 2);
    assert!(
        writer
            .mutate_library(&[(ids[1].0, Uuid::new_v4())], Delete)
            .is_err()
    );
}

#[test]
fn missing_and_relocated_members_refresh_the_stack_without_rewriting_healthy_rows() {
    use wdrop_domain::ReferenceHealth;
    let dir = tempdir().unwrap();
    let db = dir.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&db).unwrap();
    let reader = DatabaseReader::open(&db).unwrap();
    let source = tempdir().unwrap();
    let files = ["a.txt", "b.txt"].map(|name| source.path().join(name));
    for file in &files {
        fs::write(file, "source").unwrap();
    }
    writer
        .import_files(&files, Zone::Library, StorageMode::Reference, None)
        .unwrap();
    let root = key(&rows(&reader, QueryScope::Zone(Zone::Library))[0]);
    let child = key(&reader.expand_stack(root).unwrap()[0]);
    fs::remove_file(&files[0]).unwrap();
    assert_eq!(
        writer.check_reference_health(root.1).unwrap(),
        ReferenceHealth::Missing
    );
    assert_eq!(
        reader.reference_health(root.1).unwrap(),
        Some(ReferenceHealth::Missing)
    );
    writer.relocate_reference(child.1, &files[1]).unwrap();
    assert_eq!(
        reader.reference_health(root.1).unwrap(),
        Some(ReferenceHealth::Ok)
    );
    let version = reader.data_version().unwrap();
    assert_eq!(
        writer.check_reference_health(root.1).unwrap(),
        ReferenceHealth::Ok
    );
    assert_eq!(reader.data_version().unwrap(), version);
}

#[test]
fn undo_member_pin_rejoins_the_current_stack_and_restores_its_fingerprint() {
    use wdrop_persistence::LibraryMutation::*;
    let dir = tempdir().unwrap();
    let db = dir.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&db).unwrap();
    let reader = DatabaseReader::open(&db).unwrap();
    let source = tempdir().unwrap();
    let files = ["a.txt", "b.txt"].map(|name| source.path().join(name));
    for file in &files {
        fs::write(file, "content").unwrap();
    }
    let row = writer.save_clipboard_files(&files, None, None).unwrap();
    let parent = key(&reader.recent_items("clipboard", 1).unwrap()[0]);
    let members = reader.expand_stack(parent).unwrap();
    let first = key(&members[0]);
    let undo = writer.mutate_library(&[first], Pin).unwrap();
    assert_eq!(
        writer
            .save_clipboard_files(&files[1..], None, None)
            .unwrap(),
        row
    );
    writer
        .mutate_library(&[key(&members[1])], Rename("Keep this".into()))
        .unwrap();
    writer.undo_library_mutation(undo).unwrap();
    let restored = reader.expand_stack(parent).unwrap();
    assert_eq!(restored.len(), 2);
    assert_eq!(key(&restored[0]), first);
    assert_eq!(restored[1].title, "Keep this");
    assert_eq!(
        writer.save_clipboard_files(&files, None, None).unwrap(),
        row
    );
}

#[test]
fn rich_edits_keep_identity_title_source_and_full_formats_across_deletion() {
    use wdrop_persistence::{LibraryMutation::*, Representation};
    let dir = tempdir().unwrap();
    let db = dir.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&db).unwrap();
    let reader = DatabaseReader::open(&db).unwrap();
    let folder = writer.create_collection("Notes").unwrap();
    let item = writer
        .add_content(
            &[Representation::plain_text("before")],
            Zone::Shelf,
            Some(folder),
            Some("app.editor"),
            Some("Editor"),
        )
        .unwrap();
    writer
        .mutate_library(&[item], Rename("Title".into()))
        .unwrap();
    let formats = vec![
        Representation {
            item_index: 0,
            type_id: "public.html".into(),
            data: b"<b>after</b>".to_vec(),
        },
        Representation::plain_text("after"),
    ];
    writer
        .mutate_library(&[item], EditContent(formats.clone()))
        .unwrap();
    writer.mutate_library(&[item], Delete).unwrap();
    writer.mutate_library(&[item], Restore).unwrap();
    let current = &rows(&reader, QueryScope::Collection(folder))[0];
    assert_eq!(key(current), item);
    assert_eq!(current.kind, "richText");
    assert_eq!(current.title, "Title");
    assert_eq!(current.source_app.as_deref(), Some("app.editor"));
    assert_eq!(reader.representations(item.0).unwrap(), formats);
    let clipboard = writer
        .save_clipboard_text("first", None, None)
        .unwrap()
        .unwrap();
    let clip = key(&reader.recent_items("clipboard", 1).unwrap()[0]);
    writer
        .mutate_library(&[clip], EditContent(formats.clone()))
        .unwrap();
    assert_eq!(
        writer.save_clipboard(&formats, None, None).unwrap(),
        Some(clipboard)
    );
}

#[test]
fn moved_stack_can_be_recovered_and_put_back_without_losing_originals() {
    use wdrop_persistence::LibraryMutation::*;
    let dir = tempdir().unwrap();
    let db = dir.path().join("wdrop.sqlite");
    let trash = tempdir().unwrap();
    let writer = DatabaseWriter::open_with_trash(&db, move |path| {
        fs::rename(path, trash.path().join(Uuid::new_v4().to_string()))
    })
    .unwrap();
    let reader = DatabaseReader::open(&db).unwrap();
    let source = tempdir().unwrap();
    let files = ["x.txt", "y.txt"].map(|name| source.path().join(name));
    for file in &files {
        fs::write(file, "original").unwrap();
    }
    let folder = writer.create_collection("Moved").unwrap();
    writer
        .import_files(&files, Zone::Library, StorageMode::Moved, Some(folder))
        .unwrap();
    let root = key(&rows(&reader, QueryScope::Collection(folder))[0]);
    writer.manage(&[root], Delete).unwrap();
    assert_eq!(key(&rows(&reader, QueryScope::RecentlyDeleted)[0]), root);
    writer.manage(&[root], Restore).unwrap();
    assert_eq!(key(&rows(&reader, QueryScope::Collection(folder))[0]), root);
    writer.put_back(root.1).unwrap();
    for file in files {
        assert_eq!(fs::read(file).unwrap(), b"original");
    }
}

#[test]
fn undo_collection_assignment_preserves_prior_membership_and_unpins_new_items() {
    use wdrop_persistence::LibraryMutation::*;
    let dir = tempdir().unwrap();
    let db = dir.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&db).unwrap();
    let reader = DatabaseReader::open(&db).unwrap();
    let folder = writer.create_collection("Folder").unwrap();
    writer.add_text("existing", Some(folder)).unwrap();
    let old = key(&rows(&reader, QueryScope::Collection(folder))[0]);
    writer.save_clipboard_text("new", None, None).unwrap();
    let new = key(&reader.recent_items("clipboard", 1).unwrap()[0]);
    let undo = writer
        .mutate_library(&[old, new], AddToCollection(folder))
        .unwrap();
    assert_eq!(reader.collections().unwrap()[0].item_count, 2);
    writer.undo_library_mutation(undo).unwrap();
    assert_eq!(key(&reader.recent_items("clipboard", 1).unwrap()[0]), new);
    writer.mutate_library(&[new], Pin).unwrap();
    assert_eq!(reader.collections().unwrap()[0].item_count, 1);
    let undo = writer
        .mutate_library(&[old], RemoveFromCollection(folder))
        .unwrap();
    writer.undo_library_mutation(undo).unwrap();
    assert_eq!(key(&rows(&reader, QueryScope::Collection(folder))[0]), old);
}

#[test]
fn editing_a_url_saves_the_same_fallback_as_a_new_entry() {
    use wdrop_persistence::{LibraryMutation, Representation};
    let dir = tempdir().unwrap();
    let db = dir.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&db).unwrap();
    let reader = DatabaseReader::open(&db).unwrap();
    writer.add_text("before", None).unwrap();
    let item = key(&reader.recent_items("library", 1).unwrap()[0]);
    let url = "https://example.com/article";
    let format = Representation {
        item_index: 0,
        type_id: "public.url".into(),
        data: url.as_bytes().to_vec(),
    };
    writer
        .mutate_library(&[item], LibraryMutation::EditContent(vec![format]))
        .unwrap();
    assert!(
        reader
            .representations(item.0)
            .unwrap()
            .contains(&Representation::plain_text(url))
    );
}
