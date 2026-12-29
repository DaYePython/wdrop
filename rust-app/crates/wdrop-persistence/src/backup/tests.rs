use super::*;
use crate::{DatabaseReader, DatabaseWriter};
use std::fs;
use wdrop_domain::{StorageMode, Zone};

pub(crate) fn fixture(parent: &Path, name: &str) -> AppPaths {
    let paths = AppPaths {
        root: parent.join(name),
    };
    let writer = DatabaseWriter::open(&paths.database()).unwrap();
    writer.save_clipboard_text(name, None, None).unwrap();
    let collection = writer.create_collection("Archive").unwrap();
    let original = parent.join(format!("{name}.txt"));
    fs::write(&original, b"embedded file").unwrap();
    writer
        .file_lifecycle()
        .import_files(
            &[original],
            Zone::Library,
            StorageMode::Copy,
            Some(collection),
        )
        .unwrap();
    writer.connection.execute("INSERT INTO agentClient(clientKey, displayName, firstSeenAt, lastCallAt) VALUES('private-session-id', 'Agent', 0, 0)", []).unwrap();
    paths
}

#[test]
fn export_includes_wal_content_and_attachments_without_client_records() {
    let temp = tempfile::tempdir().unwrap();
    let paths = fixture(temp.path(), "原始记录");
    let writer = DatabaseWriter::open(&paths.database()).unwrap();
    writer
        .save_clipboard_text("uncheckpointed", None, None)
        .unwrap();
    let dest = temp.path().join("test.wdropbackup");
    let cancel = Cancellation::default();
    export(&paths, true, &dest, None, &cancel).unwrap();
    let restored = prepare_restore(&paths, &dest, None, &cancel).unwrap();
    assert_eq!(restored.summary.items, 3);
    let staged = AppPaths {
        root: restored.stage.path().to_owned(),
    };
    database::verify_blobs(&staged).unwrap();
    let db = database::reader(&staged.database()).unwrap();
    for (table, count) in [
        ("agentClient", 0),
        ("itemCollection", 1),
        ("collectionItem", 1),
        ("representation", 2),
    ] {
        let actual: i64 = db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(actual, count, "{table}");
    }
    let reader = DatabaseReader::open(&staged.database()).unwrap();
    assert_eq!(
        reader
            .search_items("clipboard", "uncheckpointed", 10)
            .unwrap()
            .len(),
        1
    );
    let hash = database::hashes(&db).unwrap().pop().unwrap();
    assert_eq!(
        fs::read(crate::content::blob_path(&staged.root, &hash).unwrap()).unwrap(),
        b"embedded file"
    );
}

#[test]
fn encrypted_backup_requires_correct_passphrase_and_authenticates_entire_file() {
    let temp = tempfile::tempdir().unwrap();
    let paths = fixture(temp.path(), "private");
    let dest = temp.path().join("test.wdropbackup");
    let cancel = Cancellation::default();
    let passphrase = || Some(SecretString::from(String::from(" test密码 ")));
    export(&paths, false, &dest, passphrase(), &cancel).unwrap();
    assert!(matches!(
        prepare_restore(&paths, &dest, None, &cancel),
        Err(TransferError::Locked)
    ));
    let wrong = Some(SecretString::from(String::from("wrong")));
    assert!(matches!(
        prepare_restore(&paths, &dest, wrong, &cancel),
        Err(TransferError::Decryption)
    ));
    assert_eq!(
        prepare_restore(&paths, &dest, passphrase(), &cancel)
            .unwrap()
            .summary
            .items,
        2
    );
    let mut bytes = fs::read(&dest).unwrap();
    assert!(!bytes.windows(12).any(|chunk| chunk == b"wdrop.sqlite"));
    bytes.pop();
    fs::write(&dest, bytes).unwrap();
    assert!(prepare_restore(&paths, &dest, passphrase(), &cancel).is_err());
}

#[test]
fn malformed_or_cancelled_backups_do_not_overwrite_data() {
    let temp = tempfile::tempdir().unwrap();
    let paths = fixture(temp.path(), "original");
    let dest = temp.path().join("previous.wdropbackup");
    fs::write(&dest, b"existing backup").unwrap();
    let cancel = Cancellation::default();
    let busy = crate::FileOperationGuard::acquire(&paths.root).unwrap();
    assert!(matches!(
        export(&paths, true, &dest, None, &cancel),
        Err(TransferError::Busy)
    ));
    drop(busy);
    assert!(prepare_restore(&paths, &dest, None, &cancel).is_err());
    assert!(export(&paths, false, &paths.database(), None, &cancel).is_err());
    cancel.cancel();
    assert!(matches!(
        export(&paths, true, &dest, None, &cancel),
        Err(TransferError::Cancelled)
    ));
    assert_eq!(fs::read(dest).unwrap(), b"existing backup");
    database::verify_blobs(&paths).unwrap();
}

#[test]
fn rejects_incompatible_manifest_paths_and_file_checksums_before_restore() {
    use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};
    let temp = tempfile::tempdir().unwrap();
    let paths = fixture(temp.path(), "live");
    let original = temp.path().join("original.wdropbackup");
    let damaged = temp.path().join("damaged.wdropbackup");
    let cancel = Cancellation::default();
    export(&paths, true, &original, None, &cancel).unwrap();
    let mut archive = ZipArchive::new(File::open(&original).unwrap()).unwrap();
    let manifest: serde_json::Value =
        serde_json::from_reader(archive.by_name("wdrop-backup.json").unwrap()).unwrap();
    let mut database = Vec::new();
    archive
        .by_name("wdrop.sqlite")
        .unwrap()
        .read_to_end(&mut database)
        .unwrap();
    let blob = manifest["entries"]
        .as_object()
        .unwrap()
        .keys()
        .find(|key| key.starts_with("blobs/"))
        .unwrap();
    for fault in ["version", "path", "checksum"] {
        let mut altered = manifest.clone();
        let mut payload = b"embedded file".to_vec();
        let mut name = blob.clone();
        match fault {
            "version" => altered["schema"] = serde_json::json!(migrations::LATEST + 1),
            "path" => {
                name.push_str("/../../../../outside");
                let entries = altered["entries"].as_object_mut().unwrap();
                let entry = entries.remove(blob).unwrap();
                entries.insert(name.clone(), entry);
            }
            _ => payload[0] ^= 1,
        }
        let mut writer = ZipWriter::new(File::create(&damaged).unwrap());
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        writer.start_file("wdrop.sqlite", options).unwrap();
        writer.write_all(&database).unwrap();
        writer.start_file(&name, options).unwrap();
        writer.write_all(&payload).unwrap();
        writer.start_file("wdrop-backup.json", options).unwrap();
        serde_json::to_writer(&mut writer, &altered).unwrap();
        writer.finish().unwrap();
        assert!(
            matches!(
                prepare_restore(&paths, &damaged, None, &cancel),
                Err(TransferError::InvalidArchive)
            ),
            "{fault}"
        );
        assert!(!paths.root.join("outside").exists());
        database::verify_blobs(&paths).unwrap();
    }
}

#[test]
fn backup_preserves_deleted_rows_and_references_without_embedding_external_data() {
    let temp = tempfile::tempdir().unwrap();
    let paths = fixture(temp.path(), "store");
    let writer = DatabaseWriter::open(&paths.database()).unwrap();
    let deleted = writer.add_text("Deleted note", None).unwrap();
    writer.mark_deleted(&[deleted]).unwrap();
    let external = temp.path().join("外部引用.txt");
    fs::write(&external, b"external content").unwrap();
    let reference = writer
        .import_files(
            std::slice::from_ref(&external),
            Zone::Shelf,
            StorageMode::Reference,
            None,
        )
        .unwrap();
    let folder = temp.path().join("文件夹");
    fs::create_dir_all(folder.join("空目录")).unwrap();
    fs::write(folder.join("文档.txt"), b"saved file").unwrap();
    writer
        .import_files(&[folder], Zone::Library, StorageMode::Copy, None)
        .unwrap();
    let dest = temp.path().join("store.wdropbackup");
    let cancel = Cancellation::default();
    export(&paths, true, &dest, None, &cancel).unwrap();
    let prepared = prepare_restore(&paths, &dest, None, &cancel).unwrap();
    let staged = AppPaths {
        root: prepared.stage.path().to_owned(),
    };
    let db = database::reader(&staged.database()).unwrap();
    assert!(
        db.prepare("SELECT 1 FROM item WHERE rowID=? AND deletedAt IS NOT NULL")
            .unwrap()
            .exists([deleted])
            .unwrap()
    );
    assert!(db.prepare("SELECT 1 FROM item WHERE rowID=? AND zone='shelf' AND blobHash IS NULL AND storage='reference'").unwrap().exists([reference]).unwrap());
    let hashes = database::hashes(&db).unwrap();
    assert_eq!(hashes.len(), 2);
    let saved = hashes
        .iter()
        .map(|hash| crate::content::blob_path(&staged.root, hash).unwrap())
        .find(|path| path.is_dir())
        .unwrap();
    assert!(saved.join("空目录").is_dir());
    assert_eq!(fs::read(saved.join("文档.txt")).unwrap(), b"saved file");
    assert_eq!(fs::read(external).unwrap(), b"external content");
}
