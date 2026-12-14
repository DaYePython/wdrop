use crate::{DatabaseReader, DatabaseWriter, ItemSummary, PersistenceError, files};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

impl DatabaseReader {
    /// Resolve the displayed identity and read its ordered children in one snapshot.
    pub fn expand_stack(
        &self,
        (row, id): (i64, Uuid),
    ) -> Result<Vec<ItemSummary>, PersistenceError> {
        let db = self.connection.unchecked_transaction()?;
        let valid: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM item WHERE rowID=? AND id=? AND isStack
             AND deletedAt IS NULL AND parentRowID IS NULL)",
            params![row, id.as_bytes()],
            |r| r.get(0),
        )?;
        if !valid {
            return Err(PersistenceError::ItemUnavailable);
        }
        self.stack_members(row)
    }
}

struct Stack {
    id: [u8; 16],
    storage: String,
    fields: Vec<Value>,
    collections: Vec<([u8; 16], Value)>,
}

impl Stack {
    fn capture(db: &Connection, parent: i64) -> Result<Self, PersistenceError> {
        // Save only the parent metadata. A recreated parent gets a fresh rowID.
        let mut stack = db.query_row(
            "SELECT * FROM item WHERE rowID=? AND isStack",
            [parent],
            |r| {
                let mut fields = Vec::with_capacity(r.as_ref().column_count());
                for i in 0..r.as_ref().column_count() {
                    fields.push(
                        if r.as_ref().column_name(i)?.eq_ignore_ascii_case("rowID") {
                            Value::Null
                        } else {
                            r.get(i)?
                        },
                    );
                }
                Ok(Self {
                    id: r.get("id")?,
                    storage: r.get("storage")?,
                    fields,
                    collections: Vec::new(),
                })
            },
        )?;
        stack.collections = db.prepare(
            "SELECT c.id,l.addedAt FROM collectionItem l JOIN itemCollection c ON c.rowID=l.collectionRowID
             WHERE l.itemRowID=?",
        )?
        .query_map([parent], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
        Ok(stack)
    }

    fn rejoin(&self, db: &Connection, row: i64) -> Result<Option<i64>, PersistenceError> {
        let current = db
            .query_row("SELECT rowID FROM item WHERE id=?", [self.id], |r| {
                r.get::<_, i64>(0)
            })
            .optional()?;
        let parent = if let Some(current) = current {
            current
        } else {
            let compatible: bool = db.query_row(
                "SELECT storage=? FROM item WHERE rowID=?",
                params![self.storage, row],
                |r| r.get(0),
            )?;
            if !compatible {
                return Ok(None);
            }
            let placeholders = vec!["?"; self.fields.len()].join(",");
            db.execute(
                &format!("INSERT INTO item VALUES ({placeholders})"),
                params_from_iter(&self.fields),
            )?;
            let parent = db.last_insert_rowid();
            for (collection, added) in &self.collections {
                db.execute(
                    "INSERT OR IGNORE INTO collectionItem(collectionRowID,itemRowID,addedAt)
                    SELECT rowID,?,? FROM itemCollection WHERE id=?",
                    params![parent, added, collection],
                )?;
            }
            parent
        };
        if db.execute(
            "UPDATE item SET parentRowID=?1 WHERE rowID=?2 AND EXISTS(
            SELECT 1 FROM item p WHERE p.rowID=?1 AND p.isStack AND p.deletedAt IS NULL
            AND p.zone=item.zone AND p.storage=item.storage)",
            params![parent, row],
        )? == 0
        {
            return Ok(None);
        }
        db.execute("DELETE FROM collectionItem WHERE itemRowID=?", [row])?;
        db.execute(
            "UPDATE item SET createdAt=max(item.createdAt,f.createdAt),
             lastUsedAt=max(item.lastUsedAt,f.lastUsedAt)
             FROM item f WHERE item.rowID=? AND f.rowID=?",
            params![parent, row],
        )?;
        Ok(Some(parent))
    }
}

struct Original {
    id: [u8; 16],
    parent: Option<i64>,
    zone: String,
    created: Value,
    added: Value,
    used: Value,
}

/// An in-memory receipt for reversible deletion and pinning, including detached members.
#[derive(Default)]
pub struct LibraryUndo {
    originals: Vec<Original>,
    parents: HashMap<i64, Stack>,
    deleted_at: Option<String>,
    membership: Option<(Uuid, Vec<[u8; 16]>, bool)>,
}

impl LibraryUndo {
    pub(crate) fn detach(
        db: &Connection,
        ids: &[i64],
        deleted_at: Option<String>,
    ) -> Result<Self, PersistenceError> {
        let mut undo = Self {
            deleted_at,
            ..Default::default()
        };
        for &row in ids {
            let parent: Option<i64> =
                db.query_row("SELECT parentRowID FROM item WHERE rowID=?", [row], |r| {
                    r.get(0)
                })?;
            if let Some(parent) = parent
                && let std::collections::hash_map::Entry::Vacant(slot) = undo.parents.entry(parent)
            {
                slot.insert(Stack::capture(db, parent)?);
            }
            files::detach_member(db, row)?;
            // Detachment inherits the stack's latest capture and use times.
            let original = db.query_row(
                "SELECT id,zone,createdAt,addedAt,lastUsedAt FROM item WHERE rowID=?",
                [row],
                |r| {
                    Ok(Original {
                        id: r.get(0)?,
                        parent,
                        zone: r.get(1)?,
                        created: r.get(2)?,
                        added: r.get(3)?,
                        used: r.get(4)?,
                    })
                },
            )?;
            if let Some(at) = &undo.deleted_at {
                db.execute(
                    "UPDATE item SET deletedAt=?1 WHERE rowID=?2 OR parentRowID=?2",
                    params![at, row],
                )?;
            } else if original.zone == "library" && parent.is_none() {
                continue;
            }
            undo.originals.push(original);
        }
        Ok(undo)
    }

    pub(crate) fn membership(
        &mut self,
        db: &Connection,
        collection: Uuid,
        rows: &[i64],
        added: bool,
    ) -> Result<(), PersistenceError> {
        if !rows.is_empty() {
            let mut query = db.prepare_cached("SELECT id FROM item WHERE rowID=?")?;
            let ids = rows
                .iter()
                .map(|row| query.query_row([row], |r| r.get(0)))
                .collect::<rusqlite::Result<_>>()?;
            self.membership = Some((collection, ids, added));
        }
        Ok(())
    }

    pub fn can_undo(&self) -> bool {
        !self.originals.is_empty() || self.membership.is_some()
    }
}

impl DatabaseWriter {
    pub fn undo_library_mutation(&self, undo: LibraryUndo) -> Result<(), PersistenceError> {
        if !undo.can_undo() {
            return Err(PersistenceError::ItemUnavailable);
        }
        let db = self.transaction()?;
        if let Some((collection, ids, added)) = undo.membership {
            let mut rows = Vec::new();
            for id in ids {
                let row = db
                    .query_row(
                        "SELECT rowID FROM item WHERE id=? AND zone='library'
                     AND deletedAt IS NULL AND parentRowID IS NULL",
                        [id],
                        |r| r.get::<_, i64>(0),
                    )
                    .optional()?
                    .ok_or(PersistenceError::ItemUnavailable)?;
                rows.push(row);
            }
            if added {
                crate::collections::remove_items(&db, &rows, collection)?;
            } else {
                crate::collections::add_items(&db, &rows, collection)?;
            }
        }
        let mut refresh = HashSet::new();
        for original in undo.originals {
            let row: i64 = db
                .query_row(
                    "SELECT rowID FROM item WHERE id=?1 AND deletedAt IS ?2 AND parentRowID IS NULL
                AND (?2 IS NOT NULL OR (zone='library' AND storage!='moved'))",
                    params![original.id, undo.deleted_at],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or(PersistenceError::ItemUnavailable)?;
            if undo.deleted_at.is_some() {
                db.execute(
                    "UPDATE item SET deletedAt=NULL WHERE rowID=?1 OR parentRowID=?1",
                    [row],
                )?;
            } else {
                db.execute(
                    "UPDATE item SET zone=?1 WHERE rowID=?2 OR parentRowID=?2",
                    params![original.zone, row],
                )?;
                db.execute(
                    "UPDATE item SET createdAt=?,addedAt=? WHERE rowID=? AND lastUsedAt<=?",
                    params![original.created, original.added, row, original.used],
                )?;
            }
            if let Some(stack) = original.parent.and_then(|p| undo.parents.get(&p))
                && let Some(parent) = stack.rejoin(&db, row)?
            {
                refresh.insert(parent);
            }
        }
        for parent in refresh {
            files::refresh_stack(&db, parent, false)?;
        }
        db.commit()?;
        Ok(())
    }
}
