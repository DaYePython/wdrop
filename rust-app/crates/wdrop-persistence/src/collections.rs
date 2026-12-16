use crate::{
    DatabaseReader, DatabaseWriter, PersistenceError, query::count_value, writer::timestamp,
};
use chrono::Utc;
use rusqlite::{Connection, params};
use std::collections::HashMap;
use uuid::Uuid;

const COLOR_ORDER: [&str; 10] = [
    "blue", "orange", "green", "purple", "pink", "teal", "red", "amber", "indigo", "gray",
];

impl DatabaseWriter {
    pub fn create_collection(&self, name: &str) -> Result<Uuid, PersistenceError> {
        let db = self.transaction()?;
        let id = insert_collection(&db, name)?;
        db.commit()?;
        Ok(id)
    }

    pub fn update_collection(
        &self,
        id: Uuid,
        name: &str,
        color: &str,
    ) -> Result<(), PersistenceError> {
        if !COLOR_ORDER.contains(&color) {
            return Err(PersistenceError::InvalidColor(color.to_owned()));
        }
        self.connection.execute(
            "UPDATE itemCollection SET name=?, color=? WHERE id=?",
            params![name, color, id.as_bytes()],
        )?;
        Ok(())
    }

    pub fn delete_collection(&self, id: Uuid) -> Result<(), PersistenceError> {
        self.connection
            .execute("DELETE FROM itemCollection WHERE id=?", [id.as_bytes()])?;
        Ok(())
    }

    pub fn add_to_collection(
        &self,
        ids: &[i64],
        collection: Uuid,
    ) -> Result<Vec<i64>, PersistenceError> {
        let db = self.transaction()?;
        let added = add_items(&db, ids, collection)?;
        db.commit()?;
        Ok(added)
    }

    pub fn remove_from_collection(
        &self,
        ids: &[i64],
        collection: Uuid,
    ) -> Result<usize, PersistenceError> {
        let db = self.transaction()?;
        let removed = remove_items(&db, ids, collection)?;
        db.commit()?;
        Ok(removed)
    }
}

pub(crate) fn insert_collection(db: &Connection, name: &str) -> Result<Uuid, PersistenceError> {
    let mut counts = [0; COLOR_ORDER.len()];
    let mut colors = db.prepare("SELECT color, count(*) FROM itemCollection GROUP BY color")?;
    let mut rows = colors.query([])?;
    while let Some(row) = rows.next()? {
        let color: String = row.get(0)?;
        if let Some(index) = COLOR_ORDER.iter().position(|&entry| entry == color) {
            counts[index] = row.get::<_, i64>(1)?;
        }
    }
    let color = COLOR_ORDER[(0..counts.len()).min_by_key(|&i| counts[i]).unwrap()];
    let id = Uuid::new_v4();
    db.execute(
        "INSERT INTO itemCollection (id,name,color,createdAt,lastUsedAt) VALUES (?1,?2,?3,?4,?4)",
        params![id.as_bytes(), name, color, timestamp(Utc::now())],
    )?;
    Ok(id)
}

pub(crate) fn remove_items(
    db: &Connection,
    ids: &[i64],
    collection: Uuid,
) -> Result<usize, PersistenceError> {
    let mut remove = db.prepare(
        "DELETE FROM collectionItem WHERE itemRowID = ?
         AND collectionRowID = (SELECT rowID FROM itemCollection WHERE id = ?)",
    )?;
    let mut removed = 0;
    for id in ids {
        removed += remove.execute(params![id, collection.as_bytes()])?;
    }
    Ok(removed)
}

pub(crate) fn add_items(
    db: &Connection,
    ids: &[i64],
    collection: Uuid,
) -> Result<Vec<i64>, PersistenceError> {
    let now = timestamp(Utc::now());
    let changed = db.execute(
        "UPDATE itemCollection SET lastUsedAt=? WHERE id=?",
        params![now, collection.as_bytes()],
    )?;
    if changed == 0 {
        return Err(PersistenceError::CollectionUnavailable);
    }
    let mut added = Vec::new();
    let mut insert = db.prepare(
        "INSERT OR IGNORE INTO collectionItem (collectionRowID,itemRowID,addedAt)
         SELECT c.rowID, item.rowID, ? FROM itemCollection c, item
         WHERE c.id = ? AND item.rowID = ? AND item.parentRowID IS NULL",
    )?;
    for id in ids {
        let inserted = insert.execute(params![now, collection.as_bytes(), id])?;
        if inserted > 0 {
            added.push(*id);
        }
    }
    Ok(added)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CollectionSummary {
    pub id: Uuid,
    pub name: String,
    pub item_count: u64,
}

impl DatabaseReader {
    /// Swift's CollectionList chooses the latest membership, breaking ties by collection row ID.
    pub fn display_collections(
        &self,
        items: &[crate::ItemSummary],
    ) -> Result<HashMap<i64, Uuid>, PersistenceError> {
        let mut memberships = HashMap::new();
        if !self.query_schema.has_collection_tables() || items.is_empty() {
            return Ok(memberships);
        }
        // Bound the parameter count for large, paginated manager snapshots.
        for page in items.chunks(500) {
            let parameters = std::iter::repeat_n("?", page.len())
                .collect::<Vec<_>>()
                .join(",");
            let mut statement = self.connection.prepare_cached(&format!(
                "SELECT link.itemRowID, c.id FROM collectionItem link
                 JOIN itemCollection c ON c.rowID = link.collectionRowID
                 WHERE link.itemRowID IN ({parameters}) ORDER BY link.addedAt, link.collectionRowID"
            ))?;
            let ids = page.iter().map(|item| item.row_id);
            let mut rows = statement.query(rusqlite::params_from_iter(ids))?;
            while let Some(row) = rows.next()? {
                memberships.insert(row.get(0)?, Uuid::from_bytes(row.get(1)?));
            }
        }
        Ok(memberships)
    }

    /// Collection colors first appeared in v13. Older readers can use their default color.
    pub fn collection_colors(&self) -> Result<HashMap<Uuid, String>, PersistenceError> {
        if !self.query_schema.has_collection_tables()
            || !self.connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('itemCollection') WHERE name = 'color')",
                [],
                |row| row.get::<_, bool>(0),
            )?
        {
            return Ok(HashMap::new());
        }
        let mut statement = self
            .connection
            .prepare("SELECT id, color FROM itemCollection")?;
        let colors =
            statement.query_map([], |row| Ok((Uuid::from_bytes(row.get(0)?), row.get(1)?)))?;
        Ok(colors.collect::<Result<_, _>>()?)
    }

    pub fn collections(&self) -> Result<Vec<CollectionSummary>, PersistenceError> {
        if !self.query_schema.has_collection_tables() {
            return Ok(Vec::new());
        }
        let top_level = if self.query_schema.has_item_column("parentRowID") {
            "AND item.parentRowID IS NULL"
        } else {
            ""
        };
        let sql = format!(
            "SELECT c.id, c.name, COUNT(item.rowID)
             FROM itemCollection c
             LEFT JOIN collectionItem link ON link.collectionRowID = c.rowID
             LEFT JOIN item ON item.rowID = link.itemRowID
                AND item.zone = 'library' AND item.deletedAt IS NULL {top_level}
             GROUP BY c.rowID ORDER BY c.rowID"
        );
        let mut statement = self.connection.prepare(&sql)?;
        let mut rows = statement.query([])?;
        let mut collections = Vec::new();
        while let Some(row) = rows.next()? {
            collections.push(CollectionSummary {
                id: Uuid::from_bytes(row.get(0)?),
                name: row.get(1)?,
                item_count: count_value(row.get(2)?)?,
            });
        }
        #[cfg(target_os = "macos")]
        collections.sort_by(|a, b| {
            use objc2_foundation::NSString;
            NSString::from_str(&a.name)
                .localizedStandardCompare(&NSString::from_str(&b.name))
                .into()
        });
        #[cfg(not(target_os = "macos"))]
        collections.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(collections)
    }
}
