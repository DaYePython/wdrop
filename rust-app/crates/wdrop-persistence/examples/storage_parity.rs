//! Fixture producer and verifier for Scripts/test-rust-storage-parity.sh.
use std::{error::Error, fs, path::PathBuf};
use wdrop_domain::{StorageMode, Zone};
use wdrop_persistence::{AppPaths, ClipboardQueue, DatabaseReader, DatabaseWriter, Representation};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next().ok_or("missing mode")?;
    let dir = PathBuf::from(args.next().ok_or("missing fixture directory")?);
    let path = dir.join("store/wdrop.sqlite");
    let files = [dir.join("test file.txt"), dir.join("第二项.txt")];
    if mode == "seed" {
        if path.try_exists()? {
            return Err("fixture already exists".into());
        }
        fs::write(&files[0], b"wdrop fixture\n")?;
        fs::write(&files[1], "second\n")?;
        let folder = dir.join("folder");
        fs::create_dir(&folder)?;
        fs::create_dir(folder.join("empty"))?;
        fs::copy(&files[0], folder.join("nested.txt"))?;
        #[cfg(unix)]
        std::os::unix::fs::symlink("nested.txt", folder.join("link"))?;
        // Exercise Swift's schema comparison with an initialized LAN store.
        fs::create_dir_all(path.parent().unwrap())?;
        let _lan = wdrop_persistence::lan::Store::open(&path, [1; 32])?;
        let writer = DatabaseWriter::open(&path)?;
        let formats = [
            Representation {
                item_index: 0,
                type_id: "public.html".into(),
                data: b"<b>Rust</b>".to_vec(),
            },
            Representation::plain_text("Rust → Swift\n🦀"),
            Representation {
                item_index: 1,
                ..Representation::plain_text("另一项")
            },
        ];
        writer
            .save_clipboard(&formats, Some("fixture.rust"), Some("Rust"))?
            .ok_or("text not saved")?;
        writer.save_clipboard_files(&files, Some("com.apple.finder"), Some("Finder"))?;
        let collection = writer.create_collection("Shared fixtures")?;
        writer.import_files(
            &files[..1],
            Zone::Library,
            StorageMode::Copy,
            Some(collection),
        )?;
        writer.import_files(
            &[folder],
            Zone::Library,
            StorageMode::Copy,
            Some(collection),
        )?;
        println!("Rust wrote v20, rich text, file references, a collection and two blobs");
    } else if mode == "verify" {
        let reader = DatabaseReader::open(&path)?;
        reader.ensure_supported_schema(20)?;
        let rows = reader.recent_items("clipboard", 10)?;
        assert_eq!(rows.len(), 3);
        let swift = rows
            .iter()
            .find(|row| row.title == "Swift → Rust")
            .ok_or("missing Swift row")?;
        let text = "Swift → Rust\n末尾 🐦";
        assert_eq!(
            reader.representations(swift.row_id)?,
            [Representation::plain_text(text)]
        );
        assert_eq!(
            reader.search_items("clipboard", "末尾", 10)?[0].id,
            swift.id
        );
        let stack = rows
            .iter()
            .find(|row| row.is_stack)
            .ok_or("missing stack")?;
        let resolved = reader.file_paths(stack.row_id)?;
        assert_eq!(resolved.len(), files.len());
        for (actual, expected) in resolved.iter().zip(&files) {
            assert_eq!(actual.canonicalize()?, expected.canonicalize()?);
        }
        let writer = DatabaseWriter::open(&path)?;
        assert_eq!(
            writer.save_clipboard_files(&files, None, None)?,
            stack.row_id
        );
        assert_eq!(
            writer.save_clipboard_text(text, Some("fixture.rust"), Some("Rust"))?,
            Some(swift.row_id)
        );
        assert_eq!(reader.recent_items("clipboard", 10)?.len(), 3);
        assert_eq!(reader.collections()?[0].item_count, 3);
        let paths = AppPaths {
            root: dir.join("store"),
        };
        let queue = ClipboardQueue::new(paths.clone());
        let now = chrono::DateTime::from_timestamp(1_800_000_001, 0).unwrap();
        let policy = wdrop_domain::RegisteredPreferenceDefaults {
            clipboard_retention_days: 0,
            ..Default::default()
        };
        queue.flush(&policy, now)?;
        let rows = reader.recent_items("clipboard", 10)?;
        let color = rows
            .iter()
            .find(|row| row.kind == "color")
            .ok_or("lost pending Swift color")?;
        assert_eq!(color.title, "#00FF00");
        assert_eq!(reader.representations(color.row_id)?.len(), 1);
        let preview = rows
            .iter()
            .find(|row| row.title == "Partial text")
            .ok_or("lost preview")?;
        assert!(preview.is_sensitive);
        let conn = rusqlite::Connection::open(&path)?;
        assert!(conn.query_row(
            "SELECT isPreviewOnly FROM item WHERE rowID=?",
            [preview.row_id],
            |row| row.get::<_, bool>(0)
        )?);
        let moved = rows
            .iter()
            .find(|row| row.title == "before.txt")
            .ok_or("lost reference")?;
        assert_eq!(
            reader.file_paths(moved.row_id)?[0].canonicalize()?,
            dir.join("after.txt").canonicalize()?
        );
        assert_eq!(rows.len(), 8);
        let queued = rows
            .iter()
            .find(|row| row.title == "Queued")
            .ok_or("pending rich text")?;
        assert_eq!(queued.created_at, "2027-01-15 08:00:00.125");
        assert_eq!(queued.source_app.as_deref(), Some("fixture.swift"));
        assert_eq!(
            reader.representations(queued.row_id)?[0].data,
            b"<b>Queued</b>"
        );
        let reversed = rows
            .iter()
            .find(|row| row.is_stack && row.row_id != stack.row_id)
            .ok_or("pending file stack")?;
        assert_eq!(
            reader.file_paths(reversed.row_id)?[0].canonicalize()?,
            files[1].canonicalize()?
        );
        assert_eq!(fs::read_dir(paths.clipboard_pending())?.count(), 0);
        println!(
            "Rust recovered Swift v1 rich text, native color, preview flags, a stack and a renamed file"
        );
        println!(
            "Rust read Swift formats, FTS results, bookmarks and collection membership, then reused the Swift row"
        );
    } else {
        return Err("expected seed or verify".into());
    }
    Ok(())
}
