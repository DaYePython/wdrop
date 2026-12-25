use super::*;
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use std::{path::Path, sync::Arc};
use unicode_segmentation::UnicodeSegmentation;
use uuid::Uuid;
use wdrop_domain::{contains_sensitive_content, representation_fingerprint};
use wdrop_persistence::Representation;
use wdrop_platform::SheetDialog;

type Key = (i64, Uuid);

#[derive(Clone, PartialEq)]
struct Snapshot {
    title: String,
    renamed: bool,
    kind: String,
    sensitive: bool,
    override_sensitive: Option<bool>,
    hash: Option<String>,
    search: String,
    fetched: Option<rusqlite::types::Value>,
    parent: Option<i64>,
    formats: Option<Arc<Vec<Representation>>>,
}

impl Snapshot {
    fn read(conn: &Connection, (row, id): Key) -> Result<Self, PersistenceError> {
        let (mut item,editable)=conn.query_row("SELECT title,isRenamed,kind,isSensitive,sensitivityOverride,contentHash,searchText,linkFetchedAt,parentRowID,
             zone!='shelf' AND storage='copy' AND blobHash IS NULL AND originalPath IS NULL AND NOT isStack AND NOT isPreviewOnly AND kind IN ('text','link','richText','color')
             FROM item WHERE rowID=? AND id=? AND deletedAt IS NULL",params![row,id.as_bytes()],|r|Ok((Self{
                title:r.get(0)?,renamed:r.get(1)?,kind:r.get(2)?,sensitive:r.get(3)?,override_sensitive:r.get(4)?,hash:r.get(5)?,search:r.get(6)?,fetched:r.get(7)?,parent:r.get(8)?,formats:None,
             },r.get::<_,bool>(9)?)))?;
        if editable {
            let mut stmt=conn.prepare("SELECT itemIndex,type,data FROM representation WHERE itemRowID=? ORDER BY itemIndex,position")?;
            let formats = stmt
                .query_map([row], |r| {
                    Ok(Representation {
                        item_index: {
                            let index: i64 = r.get(0)?;
                            usize::try_from(index)
                                .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, index))?
                        },
                        type_id: r.get(1)?,
                        data: r.get(2)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            item.formats = Some(Arc::new(formats));
        }
        Ok(item)
    }

    fn text(&self) -> Option<&str> {
        Some(
            self.formats
                .as_ref()?
                .iter()
                .find(|f| f.type_id == "public.utf8-plain-text")
                .and_then(|f| std::str::from_utf8(&f.data).ok())
                .unwrap_or(&self.search),
        )
    }

    fn edited(&self, name: String, body: Option<String>) -> Option<Self> {
        let mut next = self.clone();
        if let Some(text) = body {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return None;
            }
            if Some(text.as_str()) != self.text() {
                let format = Representation::plain_text(&text);
                let color = matches!(trimmed.len(), 4 | 7)
                    && trimmed.starts_with('#')
                    && trimmed[1..].bytes().all(|b| b.is_ascii_hexdigit());
                let link = trimmed.contains("://")
                    && !trimmed.contains(char::is_whitespace)
                    && url::Url::parse(trimmed).is_ok_and(|url| {
                        matches!(url.scheme(), "http" | "https") && url.has_host()
                    });
                next.kind = if color {
                    "color"
                } else if link {
                    "link"
                } else {
                    "text"
                }
                .into();
                next.search = if color {
                    trimmed.to_ascii_uppercase()
                } else {
                    trimmed.graphemes(true).take(100_000).collect()
                };
                next.sensitive = next
                    .override_sensitive
                    .unwrap_or_else(|| !color && contains_sensitive_content(&next.search));
                next.hash = Some(representation_fingerprint(&[(
                    0,
                    &format.type_id,
                    &format.data,
                )]));
                next.formats = Some(Arc::new(vec![format]));
                next.fetched = None;
            } else if name == if self.renamed { &self.title } else { "" } {
                return None;
            }
            next.renamed = !name.is_empty();
            next.title = if next.renamed {
                name
            } else {
                next.search
                    .split([
                        '\r', '\n', '\u{B}', '\u{C}', '\u{85}', '\u{2028}', '\u{2029}',
                    ])
                    .next()?
                    .trim()
                    .graphemes(true)
                    .take(200)
                    .collect()
            };
        } else if !name.is_empty() && name != self.title {
            next.title = name;
            next.renamed = true;
        } else {
            return None;
        }
        Some(next)
    }
}

pub(crate) struct Change {
    key: Key,
    expected: Snapshot,
    replacement: Snapshot,
}

impl Change {
    // LibraryMutation validates identity but has no expected-version argument. Hold the
    // write lock from the comparison through the last format, including on undo.
    pub(super) fn apply(self, path: &Path, db: &DatabaseWriter) -> Result<Self, PersistenceError> {
        let mut conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        wdrop_persistence::lan::observe(&conn, path);
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if Snapshot::read(&tx, self.key)? != self.expected {
            return Err(PersistenceError::ItemUnavailable);
        }
        let (row, id) = self.key;
        let next = &self.replacement;
        if next.parent.is_some() {
            // A file member also updates its parent stack's title and search index.
            drop(tx);
            db.mutate_library(&[self.key], ManagementAction::Rename(next.title.clone()))?;
            if !next.renamed {
                conn.execute("UPDATE item SET isRenamed=0 WHERE rowID=? AND id=? AND title=? AND deletedAt IS NULL",params![row,id.as_bytes(),next.title])?;
            }
        } else {
            if next.formats != self.expected.formats {
                let formats = next
                    .formats
                    .as_ref()
                    .ok_or(PersistenceError::ItemUnavailable)?;
                tx.execute("UPDATE item SET title=?,isRenamed=?,kind=?,searchText=?,contentHash=?,isSensitive=?,linkFetchedAt=? WHERE rowID=?",params![next.title,next.renamed,next.kind,next.search,next.hash,next.sensitive,next.fetched,row])?;
                tx.execute("DELETE FROM representation WHERE itemRowID=?", [row])?;
                let mut positions = HashMap::new();
                let mut insert=tx.prepare("INSERT INTO representation(itemRowID,itemIndex,position,type,data) VALUES(?,?,?,?,?)")?;
                for f in formats.iter() {
                    let position = positions.entry(f.item_index).or_insert(0i64);
                    let index = i64::try_from(f.item_index)
                        .map_err(|_| PersistenceError::ItemUnavailable)?;
                    insert.execute(params![row, index, *position, f.type_id, f.data])?;
                    *position += 1;
                }
            } else {
                tx.execute(
                    "UPDATE item SET title=?,isRenamed=? WHERE rowID=?",
                    params![next.title, next.renamed, row],
                )?;
            }
            tx.commit()?;
        }
        Ok(Self {
            key: self.key,
            expected: self.replacement,
            replacement: self.expected,
        })
    }
}

impl SheetWindow {
    pub(crate) fn edit_card(&mut self, rename: bool, window: &Window, cx: &mut Context<Self>) {
        if !CAPABILITIES.native_dialogs.available() {
            self.show_notice("Unavailable", cx);
            return;
        }
        if !self.shown
            || !self.writable
            || self.loading
            || self.mutation_busy
            || self.dialog_task.is_some()
            || self.browse.scope == Scope::RecentlyDeleted
            || self.selection.ordered.len() != 1
        {
            return;
        }
        let Some(item) = self.selected_cards().pop() else {
            return;
        };
        let Some(id) = item.id else {
            return;
        };
        let key = (item.row_id, id);
        let path = self.database.clone();
        let chinese = self.chinese;
        let load = cx.background_spawn(async move {
            let conn = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let tx = conn.unchecked_transaction()?;
            Snapshot::read(&tx, key)
        });
        self.dialog_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let loaded = load.await;
            let result = if let Ok(current) = &loaded {
                let t = |key| localized(key, chinese, false);
                let text = if rename { None } else { current.text() };
                let initial = if text.is_none() || current.renamed {
                    &current.title
                } else {
                    ""
                };
                SheetDialog::edit(
                    t(if text.is_some() { "Edit" } else { "Rename" }),
                    t(if text.is_some() { "Save" } else { "Rename" }),
                    t("Cancel"),
                    t(if text.is_some() {
                        "Name (Optional)"
                    } else {
                        "Name"
                    }),
                    initial,
                    text,
                    (current.kind == "richText")
                        .then(|| t("Saving removes the original formatting.")),
                )
                .await
            } else {
                None
            };
            let _ = weak.update_in(cx, |sheet, window, cx| {
                sheet.dialog_task = None;
                if !sheet.shown || !sheet.writable {
                    return;
                }
                sheet.present(window, true, cx);
                let Ok(expected) = loaded else {
                    sheet.show_notice("Unavailable", cx);
                    return;
                };
                let Some((name, body)) = result else {
                    return;
                };
                let path = sheet.database.clone();
                sheet.run_mutation(
                    "Changes saved",
                    move |db| {
                        let replacement = expected
                            .edited(name, body)
                            .ok_or(PersistenceError::Cancelled)?;
                        let undo = Change {
                            key,
                            expected,
                            replacement,
                        }
                        .apply(&path, db)?;
                        Ok(Some(CardUndo::Edit(Box::new(undo))))
                    },
                    cx,
                );
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use uuid::Uuid;
    use wdrop_persistence::lan::{Pair, Store};
    use wdrop_persistence::{DatabaseReader, DatabaseWriter, ManagementAction};

    #[test]
    fn clearing_a_shared_custom_title_sends_the_automatic_title() {
        let local_directory = tempdir().unwrap();
        let remote_directory = tempdir().unwrap();
        let local_path = local_directory.path().join("wdrop.sqlite");
        let remote_path = remote_directory.path().join("wdrop.sqlite");
        let local = Store::open(&local_path, [1; 32]).unwrap();
        let remote = Store::open(&remote_path, [2; 32]).unwrap();
        let writer = DatabaseWriter::open(&local_path).unwrap();
        let session = Uuid::new_v4();
        let local_pair = Pair {
            peer: [2; 32],
            session,
            name: "remote".into(),
        };
        let remote_pair = Pair {
            peer: [1; 32],
            session,
            name: "local".into(),
        };
        local.pair(&local_pair).unwrap();
        remote.pair(&remote_pair).unwrap();
        let row = writer
            .save_clipboard_text("shared text", None, None)
            .unwrap()
            .unwrap();
        let item = DatabaseReader::open(&local_path)
            .unwrap()
            .recent_items("clipboard", 1)
            .unwrap()
            .remove(0);
        let key = (row, item.id.unwrap());

        let initial = local.pending(local_pair.peer).unwrap();
        assert_eq!(initial.len(), 1);
        remote.receive(&remote_pair, &initial).unwrap();
        assert_eq!(
            DatabaseReader::open(&remote_path)
                .unwrap()
                .recent_items("clipboard", 1)
                .unwrap()
                .len(),
            1
        );
        let remote_id = DatabaseReader::open(&remote_path)
            .unwrap()
            .recent_items("clipboard", 1)
            .unwrap()[0]
            .id;
        writer
            .manage(
                &[(key.0, key.1)],
                ManagementAction::Rename("Custom title".into()),
            )
            .unwrap();
        let renamed = local.pending(local_pair.peer).unwrap();
        remote.receive(&remote_pair, &renamed).unwrap();
        assert_eq!(
            DatabaseReader::open(&remote_path)
                .unwrap()
                .recent_items("clipboard", 1)
                .unwrap()[0]
                .title,
            "Custom title"
        );

        let connection =
            Connection::open_with_flags(&local_path, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
        let expected = Snapshot::read(&connection, key).unwrap();
        let replacement = expected
            .edited(String::new(), Some("shared text".into()))
            .unwrap();
        let undo = Change {
            key,
            expected,
            replacement,
        }
        .apply(&local_path, &writer)
        .unwrap();

        let cleared = local.pending(local_pair.peer).unwrap();
        assert_eq!(cleared.len(), 1);
        assert_eq!(cleared[0].value.as_ref().unwrap().title, None);
        remote.receive(&remote_pair, &cleared).unwrap();
        let remote_item = DatabaseReader::open(&remote_path)
            .unwrap()
            .recent_items("clipboard", 1)
            .unwrap()
            .remove(0);
        assert_eq!(remote_item.id, remote_id);
        assert_eq!(remote_item.title, "shared text");

        undo.apply(&local_path, &writer).unwrap();
        let restored = local.pending(local_pair.peer).unwrap();
        remote.receive(&remote_pair, &restored).unwrap();
        let remote_item = DatabaseReader::open(&remote_path)
            .unwrap()
            .recent_items("clipboard", 1)
            .unwrap()
            .remove(0);
        assert_eq!(remote_item.id, remote_id);
        assert_eq!(remote_item.title, "Custom title");
    }
}
