//! Fixture producer and verifier for Scripts/test-rust-storage-parity.sh.
use std::{error::Error, fs, path::PathBuf};
use wdrop_domain::{StorageMode, Zone};
use wdrop_persistence::{DatabaseReader, DatabaseWriter, Representation};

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
        std::os::unix::fs::symlink("nested.txt", folder.join("link"))?;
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
        println!("Rust wrote v19, rich text, file references, a collection and two blobs");
    } else if mode == "verify" {
        let reader = DatabaseReader::open(&path)?;
        reader.ensure_supported_schema(19)?;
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
        println!(
            "Rust read Swift formats, FTS results, bookmarks and collection membership, then reused the Swift row"
        );
    } else {
        return Err("expected seed or verify".into());
    }
    Ok(())
}
