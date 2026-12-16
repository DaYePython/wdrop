use crate::{
    DatabaseReader, DatabaseWriter, FileOperationGuard, ItemSummary, LibraryUndo, PersistenceError,
    Representation, files, writer::timestamp,
};
use chrono::Utc;
use rusqlite::{Connection, params};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use uuid::Uuid;
use wdrop_domain::{StorageMode, Zone};

/// One pasteboard item per dragged file or non-file card, in selection order.
pub struct DragExport {
    pub formats: Vec<Representation>,
    pub references_only: bool,
    cards: Vec<DraggedCard>,
    directories: Vec<tempfile::TempDir>,
    operation: Option<FileOperationGuard>,
}

pub struct DragFinish {
    pub undo: LibraryUndo,
    pub removed: usize,
}

struct DraggedCard {
    row: i64,
    id: Uuid,
    snapshot: Vec<DragRow>,
    paths: Vec<PathBuf>,
}

#[derive(PartialEq)]
struct DragRow {
    row: i64,
    id: [u8; 16],
    parent: Option<i64>,
    storage: String,
    hash: Option<String>,
    path: Option<String>,
    content: Option<String>,
    sensitive: bool,
    title: String,
}

// A drop can finish after a pin, edit, relocation or stack membership change.
fn snapshot(
    db: &Connection,
    row: i64,
    id: Uuid,
    zone: Zone,
) -> Result<Vec<DragRow>, PersistenceError> {
    let mut statement = db.prepare_cached(
        "SELECT f.rowID,f.id,f.parentRowID,f.storage,f.blobHash,f.lastKnownPath,
                f.contentHash,f.isSensitive,f.title
         FROM item root JOIN item f ON f.rowID=root.rowID OR f.parentRowID=root.rowID
         WHERE root.rowID=?1 AND root.id=?2 AND root.zone=?3 AND root.deletedAt IS NULL
           AND f.zone=root.zone AND f.deletedAt IS NULL
         ORDER BY f.rowID!=root.rowID,f.rowID",
    )?;
    let rows = statement.query_map(params![row, id.as_bytes(), zone.as_db_value()], |r| {
        Ok(DragRow {
            row: r.get(0)?,
            id: r.get(1)?,
            parent: r.get(2)?,
            storage: r.get(3)?,
            hash: r.get(4)?,
            path: r.get(5)?,
            content: r.get(6)?,
            sensitive: r.get(7)?,
            title: r.get(8)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

impl DatabaseReader {
    pub fn drag_export(
        &self,
        items: &[ItemSummary],
        zone: Zone,
        outbox: &Path,
        image_name: &str,
    ) -> Result<DragExport, PersistenceError> {
        let root = self.connection.path().and_then(|p| Path::new(p).parent());
        let operation = root
            .filter(|root| outbox == root.join("outbox"))
            .map(FileOperationGuard::acquire)
            .transpose()?;
        let transaction = self.connection.unchecked_transaction()?;
        let mut export = DragExport {
            formats: Vec::new(),
            references_only: true,
            cards: Vec::new(),
            directories: Vec::new(),
            operation,
        };
        let mut index = 0;
        for item in items {
            let Some(id) = item.id else { continue };
            let rows = snapshot(&transaction, item.row_id, id, zone)?;
            if rows.is_empty() || self.item_summary(item.row_id, id)? != *item {
                continue;
            }
            let mut paths = Vec::new();
            if item.is_file {
                for file in &rows[usize::from(item.is_stack)..] {
                    match self.file_paths_into(file.row, outbox, &mut export.directories) {
                        Ok(files) => paths.extend(files),
                        Err(
                            PersistenceError::ItemUnavailable
                            | PersistenceError::VolumeUnavailable(_),
                        ) => continue,
                        Err(error) => return Err(error),
                    }
                }
                if paths.is_empty() {
                    continue;
                }
                for path in &paths {
                    export.formats.push(file_url(path, index)?);
                    index += 1;
                }
            } else {
                let mut formats = self.representations(item.row_id)?;
                if item.kind == "link" && !formats.iter().any(|f| f.type_id == "public.url") {
                    let link = self
                        .search_text(item.row_id)?
                        .ok_or(PersistenceError::ItemUnavailable)?;
                    formats.push(Representation {
                        item_index: 0,
                        type_id: "public.url".into(),
                        data: link.into_bytes(),
                    });
                }
                if formats.is_empty() {
                    continue;
                }
                if item.kind == "image"
                    && let Some(image) = formats.iter().find(|f| f.is_image())
                {
                    let mut name = if item.is_renamed {
                        item.title.clone()
                    } else {
                        image_name.to_owned()
                    };
                    let extension = image_extension(&image.type_id);
                    if !name.to_lowercase().ends_with(&format!(".{extension}")) {
                        name.push('.');
                        name.push_str(&extension);
                    }
                    let (directory, path) = files::export_destination(outbox, &name)?;
                    fs::write(&path, &image.data)?;
                    formats.push(file_url(&path, 0)?);
                    paths.push(path);
                    export.directories.push(directory);
                }
                let start = index;
                for mut format in formats {
                    format.item_index = start
                        .checked_add(format.item_index)
                        .ok_or(PersistenceError::ItemUnavailable)?;
                    index = format
                        .item_index
                        .checked_add(1)
                        .ok_or(PersistenceError::ItemUnavailable)?;
                    export.formats.push(format);
                }
            }
            export.references_only &= item.storage == StorageMode::Reference;
            export.cards.push(DraggedCard {
                row: item.row_id,
                id,
                snapshot: rows,
                paths,
            });
        }
        transaction.commit()?;
        if export.formats.is_empty() {
            return Err(PersistenceError::ItemUnavailable);
        }
        Ok(export)
    }
}

fn file_url(path: &Path, item_index: usize) -> Result<Representation, PersistenceError> {
    let url = url::Url::from_file_path(path).map_err(|_| PersistenceError::ItemUnavailable)?;
    Ok(Representation {
        item_index,
        type_id: "public.file-url".into(),
        data: url.as_str().as_bytes().to_vec(),
    })
}

#[cfg(target_os = "macos")]
fn image_extension(kind: &str) -> String {
    objc2_uniform_type_identifiers::UTType::typeWithIdentifier(
        &objc2_foundation::NSString::from_str(kind),
    )
    .and_then(|ty| ty.preferredFilenameExtension())
    .map(|ext| ext.to_string())
    .unwrap_or_else(|| "png".into())
}

#[cfg(not(target_os = "macos"))]
fn image_extension(kind: &str) -> String {
    kind.rsplit('.').next().unwrap_or("png").to_owned()
}

impl DragExport {
    /// The receiver can open an accepted URL after the AppKit callback returns.
    pub fn keep_exports(&mut self) {
        for directory in self.directories.drain(..) {
            let _ = directory.keep();
        }
    }
}

fn moved(path: &Path) -> bool {
    path.parent()
        .is_some_and(|parent| parent.symlink_metadata().is_ok_and(|m| m.is_dir()))
        && path
            .symlink_metadata()
            .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}

impl DatabaseWriter {
    /// Only a confirmed Command-move of every exported file may take a card out of Library.
    pub fn finish_drag(
        &self,
        mut export: DragExport,
        zone: Zone,
        remove_from_shelf: bool,
        command_move: bool,
    ) -> Result<DragFinish, PersistenceError> {
        export.keep_exports();
        let _export_operation = export.operation.take();
        let _guard = self.file_operation_guard()?;
        let db = self.transaction()?;
        let mut used = Vec::new();
        let mut remove = Vec::new();
        for card in export.cards {
            if snapshot(&db, card.row, card.id, zone)? != card.snapshot {
                continue;
            }
            used.push(card.id);
            let members = card.snapshot.len() - 1;
            if members > 0 && card.paths.len() != members {
                continue;
            }
            if zone == Zone::Shelf && remove_from_shelf {
                remove.push(card.row);
            } else if zone == Zone::Library
                && command_move
                && !card.paths.is_empty()
                && card.paths.iter().all(|path| moved(path))
            {
                remove.push(card.row);
            }
        }
        let now = Utc::now();
        Self::mark_used_in(&db, &used, false, now)?;
        let removed = remove.len();
        let undo = if zone == Zone::Shelf {
            LibraryUndo::detach(&db, &remove, Some(timestamp(now)))?
        } else {
            for row in remove {
                files::detach_member(&db, row)?;
                db.execute("DELETE FROM item WHERE rowID=? AND zone='library'", [row])?;
            }
            LibraryUndo::default()
        };
        db.commit()?;
        if removed > 0 && zone == Zone::Library {
            self.reclaim_unused_content()?;
        }
        Ok(DragFinish { undo, removed })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DatabaseReader, ManagementAction};
    use std::fs;

    #[test]
    fn shelf_drag_can_remove_and_restore_while_library_requires_a_complete_move() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("store/wdrop.sqlite");
        let writer = DatabaseWriter::open(&database).unwrap();
        let source = temp.path().join("source.txt");
        fs::write(&source, "source bytes").unwrap();
        let shelf = writer
            .import_files(
                std::slice::from_ref(&source),
                Zone::Shelf,
                StorageMode::Reference,
                None,
            )
            .unwrap();
        let reader = DatabaseReader::open(&database).unwrap();
        let item = reader.recent_items("shelf", 1).unwrap().remove(0);
        let export = reader
            .drag_export(
                std::slice::from_ref(&item),
                Zone::Shelf,
                &database.with_file_name("outbox"),
                "Image",
            )
            .unwrap();
        assert!(export.references_only);
        assert_eq!(export.formats.len(), 1);
        assert_eq!(
            std::str::from_utf8(&export.formats[0].data).unwrap(),
            url::Url::from_file_path(source.canonicalize().unwrap())
                .unwrap()
                .as_str()
        );
        let _ = writer
            .finish_drag(export, Zone::Shelf, false, false)
            .unwrap();
        assert_eq!(reader.recent_items("shelf", 1).unwrap()[0].row_id, shelf);

        let item = reader.recent_items("shelf", 1).unwrap().remove(0);
        let export = reader
            .drag_export(
                std::slice::from_ref(&item),
                Zone::Shelf,
                &database.with_file_name("outbox"),
                "Image",
            )
            .unwrap();
        let finish = writer
            .finish_drag(export, Zone::Shelf, true, false)
            .unwrap();
        assert_eq!(finish.removed, 1);
        assert!(finish.undo.can_undo());
        assert!(reader.recent_items("shelf", 1).unwrap().is_empty());
        writer.undo_library_mutation(finish.undo).unwrap();
        assert_eq!(reader.recent_items("shelf", 1).unwrap()[0].row_id, shelf);

        let pin = writer
            .mutate_library_with_copies(
                &[(shelf, item.id.unwrap())],
                ManagementAction::Pin,
                &std::collections::HashSet::from([shelf]),
            )
            .unwrap();
        assert!(pin.can_undo());
        let library = reader.recent_items("library", 1).unwrap().remove(0);
        let export = reader
            .drag_export(
                std::slice::from_ref(&library),
                Zone::Library,
                &database.with_file_name("outbox"),
                "Image",
            )
            .unwrap();
        let exported = url::Url::parse(std::str::from_utf8(&export.formats[0].data).unwrap())
            .unwrap()
            .to_file_path()
            .unwrap();
        let hash: String = writer
            .connection
            .query_row(
                "SELECT blobHash FROM item WHERE id=?",
                [item.id.unwrap().as_bytes()],
                |row| row.get(0),
            )
            .unwrap();
        let blob = crate::content::blob_path(database.parent().unwrap(), &hash).unwrap();
        assert!(blob.exists());
        let destination = temp.path().join("received.txt");
        fs::rename(&exported, &destination).unwrap();
        let finish = writer
            .finish_drag(export, Zone::Library, true, true)
            .unwrap();
        assert_eq!(finish.removed, 1);
        assert!(reader.recent_items("library", 1).unwrap().is_empty());
        assert_eq!(fs::read_to_string(destination).unwrap(), "source bytes");
        assert!(!blob.exists());
    }

    #[test]
    fn partial_stack_transfer_and_changed_cards_are_retained() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("store/wdrop.sqlite");
        let writer = DatabaseWriter::open(&database).unwrap();
        let paths = ["one.txt", "two.txt"].map(|name| temp.path().join(name));
        for path in &paths {
            fs::write(path, path.file_name().unwrap().to_string_lossy().as_bytes()).unwrap();
        }
        let row = writer
            .import_files(&paths, Zone::Library, StorageMode::Copy, None)
            .unwrap();
        let reader = DatabaseReader::open(&database).unwrap();
        let item = reader.recent_items("library", 1).unwrap().remove(0);
        assert!(item.is_stack);
        let export = reader
            .drag_export(
                std::slice::from_ref(&item),
                Zone::Library,
                &database.with_file_name("outbox"),
                "Image",
            )
            .unwrap();
        let first = std::str::from_utf8(&export.formats[0].data).unwrap();
        let first = url::Url::parse(first).unwrap().to_file_path().unwrap();
        fs::remove_file(first).unwrap();
        assert_eq!(
            writer
                .finish_drag(export, Zone::Library, true, true)
                .unwrap()
                .removed,
            0
        );
        assert_eq!(reader.recent_items("library", 1).unwrap()[0].row_id, row);

        let mut export = reader
            .drag_export(
                std::slice::from_ref(&item),
                Zone::Library,
                &database.with_file_name("outbox"),
                "Image",
            )
            .unwrap();
        export.keep_exports();
        for path in &export.cards[0].paths {
            fs::remove_file(path).unwrap();
        }
        writer
            .manage(
                &[(row, item.id.unwrap())],
                ManagementAction::Rename("Changed while dragging".into()),
            )
            .unwrap();
        assert_eq!(
            writer
                .finish_drag(export, Zone::Library, true, true)
                .unwrap()
                .removed,
            0
        );
        assert_eq!(
            reader.recent_items("library", 1).unwrap()[0].title,
            "Changed while dragging"
        );
    }
}
