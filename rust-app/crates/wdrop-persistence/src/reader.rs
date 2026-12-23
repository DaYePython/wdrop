use crate::query::{self, ItemQuery, ItemQueryPage, QueryScope};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, functions::FunctionFlags, types::ValueRef,
};
use std::collections::BTreeSet;
use std::path::Path;
use thiserror::Error;
use unicode_segmentation::UnicodeSegmentation;
use wdrop_domain::StorageMode;

#[derive(Debug, Error)]
pub enum PersistenceError {
    #[error("database does not exist at {0}")]
    MissingDatabase(String),
    #[error(
        "database is newer than this Rust build (schema version {found}, supported {supported})"
    )]
    NewerDatabase { found: u32, supported: u32 },
    #[error("database does not contain a recognized wdrop schema")]
    UnrecognizedSchema,
    #[error("unknown wdrop zone {0}")]
    UnknownZone(String),
    #[error("query returned an invalid count value {0}")]
    InvalidCount(i64),
    #[error("collection queries are unavailable in this database schema")]
    UnsupportedCollectionScope,
    #[error("item is unavailable for this operation")]
    ItemUnavailable,
    #[error("storage volume unavailable at {0}. Reconnect the volume and retry.")]
    VolumeUnavailable(std::path::PathBuf),
    #[error("file operation cancelled")]
    Cancelled,
    #[error("the requested collection no longer exists")]
    CollectionUnavailable,
    #[error("invalid collection color: {0}")]
    InvalidColor(String),
    #[error("invalid pending Clipboard capture: {0}")]
    InvalidPendingCapture(String),
    #[error("agent access is currently unavailable")]
    AgentUnavailable,
    #[error("agent access is disabled or not approved")]
    AgentAccessDenied,
    #[error("the approved agent scope does not allow this zone")]
    AgentZoneNotAllowed,
    #[error("the approved agent scope does not allow this operation")]
    AgentWriteDenied,
    #[error("the item is not visible to this agent")]
    AgentNotFound,
    #[error("the file is unavailable to this agent")]
    AgentFileUnavailable,
    #[error("the operation needs the user to decide in the app")]
    AgentNeedsUser,
    #[error("the agent request is too large")]
    AgentTooLarge,
    #[error("the agent request is invalid")]
    AgentInvalidArgument,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DatabaseInspection {
    pub user_version: u32,
    pub applied_migrations: Vec<String>,
    pub tables: BTreeSet<String>,
    pub fts5_available: bool,
}

#[derive(Clone, Debug)]
pub struct ItemSummary {
    pub row_id: i64,
    pub id: Option<uuid::Uuid>,
    pub zone: wdrop_domain::Zone,
    pub title: String,
    pub search_text: String,
    pub text_character_count: usize,
    pub source_app_name: Option<String>,
    pub source_app: Option<String>,
    pub kind: String,
    pub category: Option<String>,
    pub is_stack: bool,
    pub is_file: bool,
    pub byte_size: Option<i64>,
    pub storage: StorageMode,
    pub is_sensitive: bool,
    pub is_renamed: bool,
    pub is_preview_only: bool,
    pub display_size: i64,
    pub created_at: String,
    pub is_text_truncated: bool,
}

impl PartialEq for ItemSummary {
    fn eq(&self, other: &Self) -> bool {
        self.row_id == other.row_id
            && self.id == other.id
            && self.title == other.title
            && self.search_text == other.search_text
            && self.text_character_count == other.text_character_count
            && self.source_app_name == other.source_app_name
            && self.source_app == other.source_app
            && self.kind == other.kind
            && self.category == other.category
            && self.is_stack == other.is_stack
            && self.is_file == other.is_file
            && self.byte_size == other.byte_size
            && self.storage == other.storage
            && self.is_sensitive == other.is_sensitive
            && self.is_renamed == other.is_renamed
            && self.created_at == other.created_at
            && self.is_text_truncated == other.is_text_truncated
    }
}

impl Eq for ItemSummary {}

pub struct DatabaseReader {
    pub(super) connection: Connection,
    pub(super) query_schema: QuerySchema,
}

#[derive(Clone, Debug)]
pub(super) struct QuerySchema {
    item_columns: BTreeSet<String>,
    fts_columns: Vec<String>,
    has_item_rep_size: bool,
    has_representation: bool,
    has_collection_tables: bool,
}

impl QuerySchema {
    pub(super) fn inspect(connection: &Connection) -> Result<Self, rusqlite::Error> {
        fn columns(connection: &Connection, table: &str) -> Result<Vec<String>, rusqlite::Error> {
            let mut statement = connection.prepare(&format!("PRAGMA table_info({table})"))?;
            statement
                .query_map([], |row| row.get::<_, String>(1))?
                .collect::<Result<Vec<_>, _>>()
        }

        fn has_table(connection: &Connection, table: &str) -> Result<bool, rusqlite::Error> {
            connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                [table],
                |row| row.get(0),
            )
        }

        Ok(Self {
            item_columns: columns(connection, "item")?.into_iter().collect(),
            fts_columns: columns(connection, "item_fts")?,
            has_item_rep_size: has_table(connection, "itemRepSize")?,
            has_representation: has_table(connection, "representation")?,
            has_collection_tables: has_table(connection, "collectionItem")?
                && has_table(connection, "itemCollection")?,
        })
    }

    pub(super) fn has_item_column(&self, name: &str) -> bool {
        self.item_columns.contains(name)
    }

    pub(super) fn has_item_rep_size(&self) -> bool {
        self.has_item_rep_size
    }

    pub(super) fn has_representation(&self) -> bool {
        self.has_representation
    }

    pub(super) fn has_collection_tables(&self) -> bool {
        self.has_collection_tables
    }

    pub(super) fn fts_weights(&self) -> String {
        self.fts_columns
            .iter()
            .map(|column| match column.as_str() {
                "title" => "5.0",
                "recognizedText" => "2.0",
                _ => "1.0",
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl DatabaseReader {
    /// Opens an existing database read-only and never runs migrations.
    pub fn open(path: &Path) -> Result<Self, PersistenceError> {
        if !path.is_file() {
            return Err(PersistenceError::MissingDatabase(
                path.display().to_string(),
            ));
        }
        let connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        connection.pragma_update(None, "query_only", true)?;
        register_query_functions(&connection)?;
        let query_schema = QuerySchema::inspect(&connection)?;
        Ok(Self {
            connection,
            query_schema,
        })
    }

    pub fn inspect(&self) -> Result<DatabaseInspection, PersistenceError> {
        let user_version = self
            .connection
            .pragma_query_value(None, "user_version", |row| row.get(0))?;
        let tables = self
            .connection
            .prepare(
                "SELECT name FROM sqlite_master WHERE type IN ('table', 'view') ORDER BY name",
            )?
            .query_map([], |row| row.get(0))?
            .collect::<Result<BTreeSet<String>, _>>()?;
        let applied_migrations = if tables.contains("grdb_migrations") {
            self.connection
                .prepare("SELECT identifier FROM grdb_migrations ORDER BY identifier")?
                .query_map([], |row| row.get(0))?
                .collect::<Result<Vec<String>, _>>()?
        } else {
            Vec::new()
        };
        let fts5_available = Connection::open_in_memory()?
            .execute_batch("CREATE VIRTUAL TABLE temp.wdrop_fts_probe USING fts5(value)")
            .is_ok();

        Ok(DatabaseInspection {
            user_version,
            applied_migrations,
            tables,
            fts5_available,
        })
    }

    /// Compare successive readings on this same connection to detect external commits.
    pub fn data_version(&self) -> Result<i64, PersistenceError> {
        Ok(self
            .connection
            .pragma_query_value(None, "data_version", |row| row.get(0))?)
    }

    pub fn ensure_supported_schema(&self, supported: u32) -> Result<(), PersistenceError> {
        let mut statement = self
            .connection
            .prepare("SELECT identifier FROM grdb_migrations")?;
        let migrations = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let found = migrations
            .into_iter()
            .filter_map(|value| value.strip_prefix('v')?.parse::<u32>().ok())
            .max()
            .ok_or(PersistenceError::UnrecognizedSchema)?;
        if found > supported {
            return Err(PersistenceError::NewerDatabase { found, supported });
        }
        Ok(())
    }

    /// Fetches a bounded, newest-first page for the initial read-only Sheet.
    pub fn recent_items(
        &self,
        zone: &str,
        limit: u32,
    ) -> Result<Vec<ItemSummary>, PersistenceError> {
        self.search_items(zone, "", limit)
    }

    /// Searches title, body, source app and local OCR text.
    /// Three-or-more grapheme terms use FTS5 trigrams. Short terms use escaped substring matching.
    /// Every term must match.
    pub fn search_items(
        &self,
        zone: &str,
        query: &str,
        limit: u32,
    ) -> Result<Vec<ItemSummary>, PersistenceError> {
        let zone = match zone {
            "clipboard" => wdrop_domain::Zone::Clipboard,
            "shelf" => wdrop_domain::Zone::Shelf,
            "library" => wdrop_domain::Zone::Library,
            other => return Err(PersistenceError::UnknownZone(other.to_owned())),
        };
        Ok(self
            .query_items(&ItemQuery::new(QueryScope::Zone(zone), query, limit))?
            .rows)
    }

    pub fn query_items(&self, query: &ItemQuery) -> Result<ItemQueryPage, PersistenceError> {
        query::query_items(&self.connection, &self.query_schema, query)
    }

    pub fn stack_members(&self, parent_row_id: i64) -> Result<Vec<ItemSummary>, PersistenceError> {
        query::stack_members(&self.connection, &self.query_schema, parent_row_id)
    }

    pub fn search_text(&self, row_id: i64) -> Result<Option<String>, PersistenceError> {
        self.connection
            .query_row(
                "SELECT searchText FROM item WHERE rowID = ?",
                [row_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(Into::into)
    }

    /// Only return content for the item the user actually opened, including in Recently Deleted.
    pub fn item_preview(&self, item: &ItemSummary) -> Result<String, PersistenceError> {
        let has_id_column = self.query_schema.has_item_column("id");
        let text = if let Some(id) = item.id {
            if !has_id_column {
                return Err(PersistenceError::ItemUnavailable);
            }
            self.connection
                .query_row(
                    "SELECT searchText FROM item WHERE rowID = ? AND id = ? AND isSensitive = ?",
                    rusqlite::params![item.row_id, id.as_bytes(), item.is_sensitive],
                    |row| row.get(0),
                )
                .optional()?
        } else {
            let id_filter = if has_id_column { " AND id IS NULL" } else { "" };
            let query = format!(
                "SELECT searchText FROM item WHERE rowID = ? AND zone = ? AND title = ?
                 AND kind = ? AND isSensitive = ? AND CAST(createdAt AS TEXT) = ?
                 AND substr(searchText, 1, 1001) = ?{id_filter}"
            );
            self.connection
                .query_row(
                    &query,
                    rusqlite::params![
                        item.row_id,
                        item.zone.as_db_value(),
                        item.title,
                        item.kind,
                        item.is_sensitive,
                        item.created_at,
                        item.search_text,
                    ],
                    |row| row.get(0),
                )
                .optional()?
        };
        text.ok_or(PersistenceError::ItemUnavailable)
    }
}

pub(crate) fn register_query_functions(connection: &Connection) -> rusqlite::Result<()> {
    connection.create_scalar_function(
        "wdrop_grapheme_count",
        1,
        FunctionFlags::SQLITE_DETERMINISTIC,
        |context| {
            let ValueRef::Text(bytes) = context.get_raw(0) else {
                return Ok(0_i64);
            };
            let text = std::str::from_utf8(bytes)
                .map_err(|error| rusqlite::Error::UserFunctionError(Box::new(error)))?;
            Ok(text.graphemes(true).count() as i64)
        },
    )?;
    connection.create_scalar_function(
        "wdrop_classification_excerpt",
        3,
        FunctionFlags::SQLITE_DETERMINISTIC,
        |context| {
            let text = context.get_raw(0).as_str()?;
            let file = context.get::<bool>(1)?;
            let limit = context.get::<u32>(2)? as usize;
            let excerpt = wdrop_domain::item_excerpt(text, file);
            Ok(excerpt.map(|body| body.graphemes(true).take(limit).collect::<String>()))
        },
    )?;
    connection.create_scalar_function(
        "wdrop_app_excluded",
        2,
        FunctionFlags::SQLITE_DETERMINISTIC,
        |context| {
            let ValueRef::Text(source_bytes) = context.get_raw(0) else {
                return Ok(0_i64);
            };
            let ValueRef::Text(list_bytes) = context.get_raw(1) else {
                return Ok(0_i64);
            };
            let Ok(source) = std::str::from_utf8(source_bytes) else {
                return Ok(0_i64);
            };
            let Ok(list_json) = std::str::from_utf8(list_bytes) else {
                return Ok(0_i64);
            };
            let Ok(rules) = serde_json::from_str::<Vec<String>>(list_json) else {
                return Ok(0_i64);
            };
            let matched =
                wdrop_domain::is_source_app_ignored(source, rules.iter().map(String::as_str));
            Ok(i64::from(matched))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::{QuerySort, QuerySortField};
    use chrono::{TimeZone, Utc};
    use rusqlite::Connection;
    use uuid::Uuid;
    use wdrop_domain::{ItemKind, StorageMode, Zone};

    fn fixture() -> (tempfile::TempDir, std::path::PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("wdrop.sqlite");
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE grdb_migrations (identifier TEXT NOT NULL PRIMARY KEY);
             INSERT INTO grdb_migrations VALUES ('v19');
             CREATE TABLE item (
                 rowID INTEGER PRIMARY KEY,
                 zone TEXT NOT NULL,
                 storage TEXT NOT NULL DEFAULT 'copy',
                 title TEXT NOT NULL,
                 searchText TEXT NOT NULL,
                 category TEXT,
                 blobHash TEXT,
                 byteSize INTEGER,
                 isStack INTEGER NOT NULL DEFAULT 0,
                 sourceAppName TEXT,
                 sourceApp TEXT,
                 kind TEXT NOT NULL,
                 recognizedText TEXT,
                 isSensitive INTEGER NOT NULL DEFAULT 0,
                 isRenamed INTEGER NOT NULL DEFAULT 0,
                 createdAt REAL NOT NULL,
                 deletedAt REAL,
                 parentRowID INTEGER
             );
             INSERT INTO item(zone, title, searchText, kind, createdAt)
                 VALUES ('clipboard', 'Newest note', 'newest body', 'text', '2026-12-12 16:00:00');
             INSERT INTO item(zone, title, searchText, kind, createdAt)
                 VALUES ('clipboard', 'Older note', 'older body', 'text', '2026-12-12 15:00:00');
             INSERT INTO item(zone, title, searchText, kind, isSensitive, createdAt)
                 VALUES ('clipboard', 'Private note', 'private body', 'text', 1, '2026-12-12 15:30:00');
             INSERT INTO item(zone, title, searchText, kind, createdAt, deletedAt)
                 VALUES ('clipboard', 'Deleted note', 'hidden', 'text', '2026-12-12 16:30:00', '2026-12-12 16:40:00');
             INSERT INTO item(zone, title, searchText, kind, createdAt, parentRowID)
                 VALUES ('clipboard', 'Stack member', 'hidden', 'file', '2026-12-12 16:30:00', 1);
             INSERT INTO item(zone, title, searchText, kind, createdAt)
                 VALUES ('shelf', 'Shelf item', 'hidden', 'text', '2026-12-12 17:00:00');
             CREATE VIRTUAL TABLE item_fts USING fts5(
                 title, searchText, sourceAppName, recognizedText,
                 content='item', content_rowid='rowID', tokenize='trigram'
             );
             INSERT INTO item_fts(item_fts) VALUES ('rebuild');
             CREATE TABLE itemRepSize (itemRowID INTEGER PRIMARY KEY, totalBytes INTEGER NOT NULL);
             CREATE TABLE itemCollection (rowID INTEGER PRIMARY KEY, id BLOB NOT NULL UNIQUE, name TEXT NOT NULL);
             CREATE TABLE collectionItem (
                 collectionRowID INTEGER NOT NULL,
                 itemRowID INTEGER NOT NULL,
                 PRIMARY KEY(collectionRowID, itemRowID)
             );
             PRAGMA user_version = 0;",
            )
            .unwrap();
        (directory, path)
    }

    fn legacy_fixture(version: u32) -> (tempfile::TempDir, std::path::PathBuf) {
        assert!(version == 11 || version == 18);
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("legacy.sqlite");
        let connection = Connection::open(&path).unwrap();
        let has_recognized_text = version >= 12;
        let recognized_column = if has_recognized_text {
            ", recognizedText TEXT"
        } else {
            ""
        };
        let recognized_fts_column = if has_recognized_text {
            ", recognizedText"
        } else {
            ""
        };
        let first_recognized_value = if has_recognized_text { ", NULL" } else { "" };
        let second_recognized_value = if has_recognized_text {
            ", 'boarding pass OCR'"
        } else {
            ""
        };
        connection
            .execute_batch(&format!(
                "CREATE TABLE grdb_migrations (identifier TEXT NOT NULL PRIMARY KEY);
                 INSERT INTO grdb_migrations VALUES ('v{version}');
                 CREATE TABLE item (
                    rowID INTEGER PRIMARY KEY, zone TEXT NOT NULL, storage TEXT NOT NULL,
                    title TEXT NOT NULL, searchText TEXT NOT NULL, category TEXT, blobHash TEXT,
                    byteSize INTEGER, isStack INTEGER NOT NULL DEFAULT 0,
                    sourceAppName TEXT, sourceApp TEXT, kind TEXT NOT NULL,
                    isSensitive INTEGER NOT NULL DEFAULT 0, isRenamed INTEGER NOT NULL DEFAULT 0,
                    createdAt TEXT NOT NULL, deletedAt TEXT, parentRowID INTEGER{recognized_column}
                 );
                 CREATE TABLE representation (itemRowID INTEGER NOT NULL, data BLOB NOT NULL);
                 INSERT INTO item(zone, storage, title, searchText, kind, byteSize, createdAt{recognized_column_names})
                    VALUES ('library', 'copy', 'Alpha invoice', 'invoice body content', 'text', NULL, '2026-12-12 16:00:00'{first_recognized_value});
                 INSERT INTO item(zone, storage, title, searchText, kind, byteSize, createdAt{recognized_column_names})
                    VALUES ('library', 'copy', 'Screenshot', 'capture', 'image', NULL, '2026-12-12 15:00:00'{second_recognized_value});
                 INSERT INTO representation(itemRowID, data) VALUES (1, zeroblob(52));
                 CREATE VIRTUAL TABLE item_fts USING fts5(
                    title, searchText, sourceAppName{recognized_fts_column},
                    content='item', content_rowid='rowID', tokenize='trigram'
                 );
                 INSERT INTO item_fts(item_fts) VALUES ('rebuild');",
                recognized_column_names = if has_recognized_text {
                    ", recognizedText"
                } else {
                    ""
                }
            ))
            .unwrap();
        (directory, path)
    }

    #[test]
    fn inspects_grdb_version_and_keeps_the_database_read_only() {
        let (_directory, path) = fixture();
        let reader = DatabaseReader::open(&path).unwrap();
        let inspection = reader.inspect().unwrap();
        assert_eq!(inspection.applied_migrations, ["v19"]);
        assert!(inspection.tables.contains("item"));
        reader.ensure_supported_schema(20).unwrap();
        assert!(matches!(
            reader.ensure_supported_schema(18),
            Err(PersistenceError::NewerDatabase {
                found: 19,
                supported: 18
            })
        ));
        assert!(reader.connection.execute("DELETE FROM item", []).is_err());
    }

    #[test]
    fn absent_database_is_not_created() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("missing.sqlite");
        assert!(matches!(
            DatabaseReader::open(&path),
            Err(PersistenceError::MissingDatabase(_))
        ));
        assert!(!path.exists());
    }

    #[test]
    fn v11_and_v18_query_with_their_own_fts_and_item_columns() {
        for version in [11, 18] {
            let (_directory, path) = legacy_fixture(version);
            let reader = DatabaseReader::open(&path).unwrap();
            reader.ensure_supported_schema(20).unwrap();
            assert_eq!(
                reader.query_schema.has_item_column("recognizedText"),
                version >= 12
            );
            assert_eq!(
                reader.query_schema.fts_weights(),
                if version == 11 {
                    "5.0, 1.0, 1.0"
                } else {
                    "5.0, 1.0, 1.0, 2.0"
                }
            );

            let query = ItemQuery::new(QueryScope::Zone(Zone::Library), "invoice", 10);
            assert_eq!(
                reader.query_items(&query).unwrap().rows[0].title,
                "Alpha invoice"
            );
            let short = ItemQuery::new(QueryScope::Zone(Zone::Library), "vo", 10);
            assert_eq!(
                reader.query_items(&short).unwrap().rows[0].title,
                "Alpha invoice"
            );

            let mut by_size = ItemQuery::new(QueryScope::Zone(Zone::Library), "", 10);
            by_size.sort = Some(QuerySort {
                field: QuerySortField::Size,
                ascending: false,
            });
            assert_eq!(
                reader.query_items(&by_size).unwrap().rows[0].title,
                "Alpha invoice"
            );

            if version == 18 {
                let ocr_long = ItemQuery::new(QueryScope::Zone(Zone::Library), "boarding", 10);
                assert_eq!(
                    reader.query_items(&ocr_long).unwrap().rows[0].title,
                    "Screenshot"
                );
                let ocr_short = ItemQuery::new(QueryScope::Zone(Zone::Library), "rd", 10);
                assert_eq!(
                    reader.query_items(&ocr_short).unwrap().rows[0].title,
                    "Screenshot"
                );
            }
        }
    }

    #[test]
    fn previews_work_for_items_in_schemas_without_item_uuids() {
        let (_directory, path) = legacy_fixture(18);
        let reader = DatabaseReader::open(&path).unwrap();
        let image = reader.item_summary_by_row(2).unwrap();

        assert!(image.id.is_none());
        assert_eq!(reader.item_preview(&image).unwrap(), "capture");
        assert_eq!(
            reader.extracted_preview(&image).unwrap().as_deref(),
            Some("boarding pass OCR")
        );
        Connection::open(&path)
            .unwrap()
            .execute(
                "UPDATE item SET zone='shelf', title='Replacement', searchText='new content',
                 createdAt='2026-12-13 16:00:00' WHERE rowID=2",
                [],
            )
            .unwrap();
        assert!(reader.item_preview(&image).is_err());
        assert!(reader.extracted_preview(&image).is_err());
    }

    #[test]
    fn recent_items_are_scoped_and_hide_deleted_and_stacked_children() {
        let (_directory, path) = fixture();
        let reader = DatabaseReader::open(&path).unwrap();
        let items = reader.recent_items("clipboard", 10).unwrap();
        assert_eq!(
            items
                .iter()
                .map(|item| item.title.as_str())
                .collect::<Vec<_>>(),
            ["Newest note", "Private note", "Older note"]
        );
        assert_eq!(items[0].search_text, "newest body");
        assert!(items[1].is_sensitive);
        assert_eq!(items[0].text_character_count, 11);
    }

    #[test]
    fn item_preview_text_is_bounded_and_reports_truncation() {
        let (_directory, path) = fixture();
        let connection = Connection::open(&path).unwrap();
        let long_text = "界".repeat(1_200);
        connection
            .execute(
                "INSERT INTO item(zone, title, searchText, kind, createdAt) VALUES ('clipboard', 'Long', ?1, 'text', '2026-12-12 17:30:00')",
                [long_text],
            )
            .unwrap();
        let reader = DatabaseReader::open(&path).unwrap();
        let items = reader.recent_items("clipboard", 1).unwrap();
        assert_eq!(items[0].search_text.chars().count(), 1_000);
        assert!(items[0].is_text_truncated);
        assert_eq!(items[0].text_character_count, 1_200);
    }

    #[test]
    fn facets_keep_query_and_time_but_ignore_paging_and_their_own_selection() {
        let (_directory, path) = fixture();
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "INSERT INTO item(zone,title,searchText,kind,category,sourceApp,sourceAppName,createdAt,blobHash) VALUES
             ('library','Meeting 1','','richText','notes','a',NULL,'2026-01-02 00:00:00.000',NULL),
             ('library','Meeting 2','','link','notes','a','Chat','2026-01-03 00:00:00.000',NULL),
             ('library','Meeting 3','','link','article','z','Browser','2026-01-03 00:00:00.000',NULL),
             ('library','Meeting 4','','pdf',NULL,NULL,NULL,'2026-01-04 00:00:00.000','abc'),
             ('library','Meeting 5','','text',NULL,NULL,NULL,'2026-01-01 00:00:00.000',NULL),
             ('library','Other','','text',NULL,NULL,NULL,'2026-01-03 00:00:00.000',NULL),
             ('clipboard','Meeting 6','','text',NULL,NULL,NULL,'2026-01-05 00:00:00.000',NULL);
             INSERT INTO item_fts(item_fts) VALUES ('rebuild');",
        ).unwrap();
        let reader = DatabaseReader::open(&path).unwrap();
        let mut query = ItemQuery::new(QueryScope::Zone(Zone::Library), "meeting", 1);
        query.offset = 90;
        query.filter.since = Some(Utc.with_ymd_and_hms(2026, 1, 2, 0, 0, 0).unwrap());
        let facets = reader.facets(&query).unwrap();
        assert_eq!(
            facets.kinds,
            [
                (ItemKind::Link, 2),
                (ItemKind::Pdf, 1),
                (ItemKind::RichText, 1)
            ]
        );
        assert_eq!(
            facets.categories,
            [("notes".to_owned(), 2), ("article".to_owned(), 1)]
        );
        assert_eq!(facets.storages, [(StorageMode::Copy, 1)]);
        assert_eq!(facets.source_apps[0].name.as_deref(), Some("Chat"));
        assert_eq!(facets.source_apps[0].count, 2);

        query.filter.kind = Some(ItemKind::Link);
        query.filter.source_app = Some("a".to_owned());
        let filtered = reader.facets(&query).unwrap();
        assert_eq!(
            filtered.kinds,
            [(ItemKind::Link, 1), (ItemKind::RichText, 1)]
        );
        assert_eq!(filtered.categories, [("notes".to_owned(), 1)]);
        assert!(filtered.storages.is_empty());
        assert_eq!(
            filtered
                .source_apps
                .iter()
                .map(|app| (app.bundle_id.as_str(), app.count))
                .collect::<Vec<_>>(),
            [("a", 1), ("z", 1)]
        );
    }

    #[test]
    fn stack_facets_count_each_parent_once_and_only_combine_matching_members() {
        let (_directory, path) = fixture();
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "INSERT INTO item(rowID,zone,storage,title,searchText,kind,category,sourceApp,createdAt,isStack) VALUES
                (20,'library','reference','Project','','file','other','finder',1,1);
             INSERT INTO item(zone,title,searchText,kind,category,createdAt,parentRowID,deletedAt) VALUES
                ('library','Doc','','document','meeting_notes',1,20,NULL),
                ('library','A','','code','source_code',1,20,NULL),
                ('library','B','','code','source_code',1,20,NULL),
                ('library','C','','image','hidden',1,20,42);",
        ).unwrap();
        let reader = DatabaseReader::open(&path).unwrap();
        let mut query = ItemQuery::new(QueryScope::Zone(Zone::Library), "代码", 1);
        query
            .category_keys
            .insert("代码".into(), vec!["source_code".into()]);
        let all = reader.facets(&query).unwrap();
        assert_eq!(all.kinds, [(ItemKind::Code, 1), (ItemKind::Document, 1)]);
        assert_eq!(
            all.categories,
            [("meeting_notes".into(), 1), ("source_code".into(), 1)]
        );
        assert_eq!(all.storages, [(StorageMode::Reference, 1)]);
        assert_eq!(all.source_apps[0].count, 1);
        query.filter.storage = Some(StorageMode::Copy);
        let storage = reader.facets(&query).unwrap();
        assert_eq!(storage.storages, all.storages);
        assert!(
            storage.kinds.is_empty()
                && storage.categories.is_empty()
                && storage.source_apps.is_empty()
        );
        query.filter.storage = None;
        query.filter.kind = Some(ItemKind::Document);
        query.filter.category = Some("source_code".into());
        let mixed = reader.facets(&query).unwrap();
        assert_eq!(mixed.kinds, [(ItemKind::Code, 1)]);
        assert_eq!(mixed.categories, [("meeting_notes".into(), 1)]);
        assert!(mixed.storages.is_empty() && mixed.source_apps.is_empty());

        db.execute("UPDATE item SET deletedAt=42 WHERE parentRowID=20", [])
            .unwrap();
        let fallback = reader
            .facets(&ItemQuery::new(QueryScope::Zone(Zone::Library), "", 1))
            .unwrap();
        assert_eq!(fallback.categories, [("other".into(), 1)]);
        db.execute("UPDATE item SET deletedAt=42 WHERE rowID=20", [])
            .unwrap();
        let deleted = reader
            .facets(&ItemQuery::new(QueryScope::RecentlyDeleted, "", 1))
            .unwrap();
        assert_eq!(
            deleted.kinds,
            [
                (ItemKind::Code, 1),
                (ItemKind::Document, 1),
                (ItemKind::Image, 1)
            ]
        );
    }

    #[test]
    fn collection_menu_preserves_empty_collections_and_counts_only_visible_library_items() {
        let (_directory, path) = fixture();
        let db = Connection::open(&path).unwrap();
        let projects = Uuid::new_v4();
        let archive = Uuid::new_v4();
        db.execute(
            "INSERT INTO itemCollection(rowID,id,name) VALUES (1,?1,'Projects'),(2,?2,'Archive')",
            rusqlite::params![projects.as_bytes(), archive.as_bytes()],
        )
        .unwrap();
        db.execute_batch(
            "INSERT INTO item(rowID,zone,title,searchText,kind,createdAt,deletedAt,parentRowID) VALUES
                (20,'library','Project','','file',1,NULL,NULL),
                (21,'library','Member','','document',1,NULL,20),
                (22,'library','Deleted','','image',1,2,NULL);
             INSERT INTO collectionItem VALUES (1,1),(1,20),(1,21),(1,22);",
        ).unwrap();
        let reader = DatabaseReader::open(&path).unwrap();
        let menu = reader.collections().unwrap();
        assert_eq!(
            menu,
            [
                crate::CollectionSummary {
                    id: archive,
                    name: "Archive".into(),
                    item_count: 0
                },
                crate::CollectionSummary {
                    id: projects,
                    name: "Projects".into(),
                    item_count: 1
                },
            ]
        );
        let scoped = ItemQuery::new(QueryScope::Collection(projects), "", 1);
        assert_eq!(
            reader.query_items(&scoped).unwrap().total_count,
            menu[1].item_count
        );
        assert_eq!(
            reader.facets(&scoped).unwrap().kinds,
            [(ItemKind::Document, 1)]
        );
        #[cfg(target_os = "macos")]
        {
            db.execute_batch("UPDATE itemCollection SET name = CASE rowID WHEN 1 THEN 'Notes 10' ELSE 'Notes 2' END").unwrap();
            assert_eq!(reader.collections().unwrap()[0].name, "Notes 2");
        }
    }

    #[test]
    fn stack_members_share_summary_fields_and_offer_on_demand_full_text() {
        let (_directory, path) = fixture();
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "INSERT INTO item(rowID,zone,title,searchText,kind,createdAt,isStack) VALUES (20,'library','Project','','file',5,1);
             INSERT INTO item(rowID,zone,title,searchText,kind,createdAt,parentRowID,deletedAt,byteSize,storage,category) VALUES
                (23,'library','B','','code',4,20,NULL,NULL,'reference',NULL),
                (22,'library','Deleted','','image',3,20,3,NULL,'copy',NULL),
                (21,'library','A','','document',2,20,NULL,39,'moved','notes');",
        ).unwrap();
        let body = format!("{}e\u{301}末尾", "a".repeat(999));
        db.execute("UPDATE item SET searchText=? WHERE rowID=21", [&body])
            .unwrap();
        let reader = DatabaseReader::open(&path).unwrap();
        let parent = reader.recent_items("library", 1).unwrap().remove(0);
        assert!(parent.is_stack && parent.is_file);
        let members = reader.stack_members(parent.row_id).unwrap();
        assert_eq!(
            members.iter().map(|item| item.row_id).collect::<Vec<_>>(),
            [21, 23]
        );
        let first = &members[0];
        assert_eq!(first.category.as_deref(), Some("notes"));
        assert_eq!(first.storage, StorageMode::Moved);
        assert_eq!(first.byte_size, Some(39));
        assert!(first.is_file && !first.is_stack && first.is_text_truncated);
        assert_eq!(first.search_text, "a".repeat(999));
        assert_eq!(reader.search_text(first.row_id).unwrap(), Some(body));
        assert_eq!(reader.search_text(-1).unwrap(), None);
        assert!(reader.stack_members(1).unwrap().is_empty());
        db.execute("UPDATE item SET deletedAt=42 WHERE rowID=20", [])
            .unwrap();
        assert!(reader.stack_members(20).unwrap().is_empty());
    }

    #[test]
    fn pre_v2_stacks_are_inferred_from_child_rows() {
        let (_directory, path) = legacy_fixture(11);
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "ALTER TABLE item DROP COLUMN isStack;
             ALTER TABLE item DROP COLUMN isRenamed;
             UPDATE grdb_migrations SET identifier='v1';
             UPDATE item SET kind='file' WHERE rowID=1;
             UPDATE item SET parentRowID=1 WHERE rowID=2;",
        )
        .unwrap();
        let reader = DatabaseReader::open(&path).unwrap();
        let mut query = ItemQuery::new(QueryScope::Zone(Zone::Library), "", 1);
        query.filter.storage = Some(StorageMode::Copy);
        let page = reader.query_items(&query).unwrap();
        assert_eq!(page.total_count, 1);
        let parent = &page.rows[0];
        assert!(parent.is_stack && parent.is_file && !parent.is_renamed);
        assert_eq!(
            reader.stack_members(parent.row_id).unwrap()[0].title,
            "Screenshot"
        );
        assert_eq!(reader.facets(&query).unwrap().kinds, [(ItemKind::Image, 1)]);
    }

    #[test]
    fn legacy_search_uses_only_current_category_terms_without_stack_or_collection_columns() {
        let (_directory, path) = legacy_fixture(11);
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "ALTER TABLE item DROP COLUMN parentRowID;
                          ALTER TABLE item DROP COLUMN isStack;
                          UPDATE item SET category='invoice' WHERE rowID=1;",
        )
        .unwrap();
        let reader = DatabaseReader::open(&path).unwrap();
        let mut query = ItemQuery::new(QueryScope::Zone(Zone::Library), "票据", 10);
        query
            .category_keys
            .insert("票据".into(), vec!["invoice".into()]);
        query
            .category_keys
            .insert("stale".into(), vec!["old".into()]);
        assert_eq!(reader.query_items(&query).unwrap().total_count, 1);
        assert_eq!(reader.facets(&query).unwrap().kinds, [(ItemKind::Text, 1)]);
        assert!(reader.collections().unwrap().is_empty());
        assert!(reader.stack_members(1).unwrap().is_empty());
        query.scope = QueryScope::Collection(Uuid::new_v4());
        assert!(matches!(
            reader.facets(&query),
            Err(PersistenceError::UnsupportedCollectionScope)
        ));
    }

    #[test]
    fn short_query_terms_use_literal_case_insensitive_substrings_and_all_terms() {
        let (_directory, path) = fixture();
        let reader = DatabaseReader::open(&path).unwrap();
        assert_eq!(
            reader.search_items("clipboard", "dy", 10).unwrap()[0].title,
            "Newest note"
        );
        assert_eq!(
            reader.search_items("clipboard", "NEW", 10).unwrap()[0].title,
            "Newest note"
        );
        assert_eq!(
            reader
                .search_items("clipboard", "new body", 10)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            reader
                .search_items("clipboard", "new missing", 10)
                .unwrap()
                .len(),
            0
        );
        assert_eq!(reader.search_items("clipboard", "%", 10).unwrap().len(), 0);
    }

    #[test]
    fn long_terms_use_fts_and_return_newest_matches_in_rank_order() {
        let (_directory, path) = fixture();
        let connection = Connection::open(&path).unwrap();
        connection.execute(
            "INSERT INTO item(zone, title, searchText, kind, createdAt) VALUES ('clipboard', 'An invoice', 'invoice number', 'text', '2026-12-12 17:20:00')",
            [],
        ).unwrap();
        connection.execute(
            "INSERT INTO item(zone, title, searchText, kind, createdAt) VALUES ('clipboard', 'Older invoice', 'invoice number', 'text', '2026-12-12 14:00:00')",
            [],
        ).unwrap();
        connection
            .execute("INSERT INTO item_fts(item_fts) VALUES ('rebuild')", [])
            .unwrap();
        let reader = DatabaseReader::open(&path).unwrap();
        let results = reader.search_items("clipboard", "invoice", 10).unwrap();
        assert_eq!(
            results
                .iter()
                .map(|item| item.title.as_str())
                .collect::<Vec<_>>(),
            ["An invoice", "Older invoice"]
        );
        assert_eq!(
            reader
                .search_items("clipboard", "invoice absent", 10)
                .unwrap()
                .len(),
            0
        );
    }

    #[test]
    fn short_search_terms_treat_like_wildcards_as_literal_text() {
        let (_directory, path) = fixture();
        let connection = Connection::open(&path).unwrap();
        connection
            .execute(
                "INSERT INTO item(zone, title, searchText, kind, createdAt) VALUES ('clipboard', '100% done', 'underscored_value', 'text', '2026-12-12 17:20:00')",
                [],
            )
            .unwrap();
        let reader = DatabaseReader::open(&path).unwrap();
        assert_eq!(
            reader.search_items("clipboard", "0%", 10).unwrap()[0].title,
            "100% done"
        );
        assert_eq!(
            reader.search_items("clipboard", "_v", 10).unwrap()[0].title,
            "100% done"
        );
        let percent_matches = reader.search_items("clipboard", "%", 10).unwrap();
        assert_eq!(percent_matches.len(), 1);
        assert_eq!(percent_matches[0].title, "100% done");
    }

    #[test]
    fn full_text_query_quotes_quotes_and_punctuation_literally() {
        let (_directory, path) = fixture();
        let connection = Connection::open(&path).unwrap();
        connection
            .execute(
                "INSERT INTO item(zone, title, searchText, kind, createdAt) VALUES ('clipboard', '100% \"done\"', 'quote and percent fixture', 'text', '2026-12-12 17:20:00')",
                [],
            )
            .unwrap();
        connection
            .execute("INSERT INTO item_fts(item_fts) VALUES ('rebuild')", [])
            .unwrap();
        let reader = DatabaseReader::open(&path).unwrap();
        assert_eq!(
            reader.search_items("clipboard", "\"done\"", 10).unwrap()[0].title,
            "100% \"done\""
        );
    }

    #[test]
    fn long_search_terms_match_source_app_and_ocr_columns() {
        let (_directory, path) = fixture();
        let connection = Connection::open(&path).unwrap();
        connection
            .execute(
                "INSERT INTO item(zone, title, searchText, sourceAppName, sourceApp, kind, createdAt) VALUES ('clipboard', 'Captured note', '', 'InvoiceDesk', 'example.invoice', 'text', '2026-12-12 17:20:00')",
                [],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO item(zone, title, searchText, kind, recognizedText, createdAt) VALUES ('clipboard', 'Screenshot', 'receipt', 'image', 'BOARDING PASS', '2026-12-12 17:10:00')",
                [],
            )
            .unwrap();
        connection
            .execute("INSERT INTO item_fts(item_fts) VALUES ('rebuild')", [])
            .unwrap();
        let reader = DatabaseReader::open(&path).unwrap();
        assert_eq!(
            reader.search_items("clipboard", "invoicedesk", 10).unwrap()[0].title,
            "Captured note"
        );
        assert_eq!(
            reader.search_items("clipboard", "boarding", 10).unwrap()[0].title,
            "Screenshot"
        );
    }

    #[test]
    fn typed_scopes_cover_active_zones_recently_deleted_and_collections() {
        let (_directory, path) = fixture();
        let connection = Connection::open(&path).unwrap();
        connection
            .execute(
                "INSERT INTO item(zone, title, searchText, kind, createdAt) VALUES ('library', 'Library item', '', 'text', '2026-12-12 18:00:00')",
                [],
            )
            .unwrap();
        let active_id = connection.last_insert_rowid();
        connection
            .execute(
                "INSERT INTO item(zone, title, searchText, kind, createdAt, deletedAt) VALUES ('library', 'Deleted library item', '', 'text', '2026-12-12 17:00:00', '2026-12-12 18:10:00')",
                [],
            )
            .unwrap();
        let deleted_id = connection.last_insert_rowid();
        connection
            .execute(
                "INSERT INTO item(zone, title, searchText, kind, createdAt, deletedAt) VALUES ('clipboard', 'Deleted clipboard item', '', 'text', '2026-12-12 17:00:00', '2026-12-12 18:10:00')",
                [],
            )
            .unwrap();

        let collection = Uuid::new_v4();
        connection
            .execute(
                "INSERT INTO itemCollection(rowID, id, name) VALUES (1, ?1, 'Projects')",
                [collection.as_bytes().as_slice()],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO collectionItem(collectionRowID, itemRowID) VALUES (1, ?1), (1, ?2)",
                rusqlite::params![active_id, deleted_id],
            )
            .unwrap();

        let reader = DatabaseReader::open(&path).unwrap();
        let all_active = reader
            .query_items(&ItemQuery::new(
                QueryScope::Zones(vec![Zone::Library, Zone::Clipboard]),
                "",
                50,
            ))
            .unwrap();
        let active_titles = all_active
            .rows
            .iter()
            .map(|item| item.title.as_str())
            .collect::<Vec<_>>();
        assert!(active_titles.contains(&"Library item"));
        assert!(!active_titles.contains(&"Deleted library item"));
        assert!(!active_titles.contains(&"Deleted clipboard item"));
        assert_eq!(all_active.total_count as usize, all_active.rows.len());

        let deleted = reader
            .query_items(&ItemQuery::new(QueryScope::RecentlyDeleted, "", 50))
            .unwrap();
        assert_eq!(
            deleted
                .rows
                .iter()
                .map(|item| item.title.as_str())
                .collect::<Vec<_>>(),
            ["Deleted library item"]
        );

        let collection_items = reader
            .query_items(&ItemQuery::new(QueryScope::Collection(collection), "", 50))
            .unwrap();
        assert_eq!(
            collection_items
                .rows
                .iter()
                .map(|item| item.title.as_str())
                .collect::<Vec<_>>(),
            ["Library item"]
        );
    }

    #[test]
    fn kind_and_category_filters_match_the_same_active_stack_member() {
        let (_directory, path) = fixture();
        let connection = Connection::open(&path).unwrap();
        connection
            .execute(
                "INSERT INTO item(zone, storage, title, searchText, kind, isStack, createdAt) VALUES ('library', 'reference', 'Mixed stack', '', 'file', 1, '2026-12-12 18:00:00')",
                [],
            )
            .unwrap();
        let parent_id = connection.last_insert_rowid();
        connection
            .execute(
                "INSERT INTO item(zone, storage, title, searchText, kind, category, parentRowID, createdAt) VALUES
                    ('library', 'reference', 'Meeting document', '', 'document', 'meeting_notes', ?1, '2026-12-12 17:00:00'),
                    ('library', 'reference', 'Source file', '', 'code', 'source_code', ?1, '2026-12-12 17:00:00')",
                [parent_id],
            )
            .unwrap();
        connection
            .execute("INSERT INTO item_fts(item_fts) VALUES ('rebuild')", [])
            .unwrap();
        let reader = DatabaseReader::open(&path).unwrap();

        let mut matching = ItemQuery::new(QueryScope::Zone(Zone::Library), "", 20);
        matching.filter.kind = Some(ItemKind::Code);
        matching.filter.category = Some("source_code".into());
        assert_eq!(
            reader.query_items(&matching).unwrap().rows[0].title,
            "Mixed stack"
        );

        let mut cross_member = matching.clone();
        cross_member.filter.category = Some("meeting_notes".into());
        assert!(reader.query_items(&cross_member).unwrap().rows.is_empty());

        let mut deleted_member_only = ItemQuery::new(QueryScope::Zone(Zone::Library), "", 20);
        deleted_member_only.filter.kind = Some(ItemKind::Code);
        connection
            .execute(
                "UPDATE item SET deletedAt = '2026-12-12 18:10:00' WHERE parentRowID = ?1 AND kind = 'code'",
                [parent_id],
            )
            .unwrap();
        assert!(
            reader
                .query_items(&deleted_member_only)
                .unwrap()
                .rows
                .is_empty()
        );
    }

    #[test]
    fn storage_filter_applies_only_to_file_items_and_since_is_inclusive() {
        let (_directory, path) = fixture();
        let connection = Connection::open(&path).unwrap();
        connection
            .execute(
                "INSERT INTO item(zone, storage, title, searchText, kind, createdAt) VALUES
                    ('library', 'copy', 'Pinned text', '', 'text', '2026-12-10 12:00:00'),
                    ('library', 'copy', 'Copied file', '', 'pdf', '2026-12-12 12:00:00'),
                    ('library', 'reference', 'Referenced file', '', 'pdf', '2026-12-12 13:00:00')",
                [],
            )
            .unwrap();
        let copied_id = connection.last_insert_rowid() - 1;
        connection
            .execute(
                "UPDATE item SET blobHash = 'hash' WHERE rowID = ?1",
                [copied_id],
            )
            .unwrap();
        let reader = DatabaseReader::open(&path).unwrap();

        let mut copies = ItemQuery::new(QueryScope::Zone(Zone::Library), "", 20);
        copies.filter.storage = Some(StorageMode::Copy);
        assert_eq!(
            reader
                .query_items(&copies)
                .unwrap()
                .rows
                .iter()
                .map(|item| item.title.as_str())
                .collect::<Vec<_>>(),
            ["Copied file"]
        );

        let mut recent = ItemQuery::new(QueryScope::Zone(Zone::Library), "", 20);
        recent.filter.since = Some(Utc.with_ymd_and_hms(2026, 12, 11, 0, 0, 0).unwrap());
        assert_eq!(
            reader
                .query_items(&recent)
                .unwrap()
                .rows
                .iter()
                .map(|item| item.title.as_str())
                .collect::<Vec<_>>(),
            ["Referenced file", "Copied file"]
        );
    }

    #[test]
    fn explicit_sort_and_pagination_keep_total_count_unbounded() {
        let (_directory, path) = fixture();
        let connection = Connection::open(&path).unwrap();
        connection
            .execute(
                "INSERT INTO item(zone, title, searchText, kind, category, sourceAppName, byteSize, createdAt) VALUES
                    ('library', 'banana', '', 'pdf', 'travel', 'Safari', 20, '2026-12-10 12:00:00'),
                    ('library', 'Apple', '', 'image', NULL, 'Notes', 300, '2026-12-11 12:00:00'),
                    ('library', 'cherry', '', 'text', 'invoice_receipt', NULL, 1, '2026-12-12 12:00:00'),
                    ('library', 'date', '', 'link', 'article_link', 'Safari', 30, '2026-12-13 12:00:00')",
                [],
            )
            .unwrap();
        let reader = DatabaseReader::open(&path).unwrap();
        let mut query = ItemQuery::new(QueryScope::Zone(Zone::Library), "", 2);
        query.sort = Some(QuerySort {
            field: QuerySortField::Title,
            ascending: true,
        });
        query.offset = 1;
        let page = reader.query_items(&query).unwrap();
        assert_eq!(page.total_count, 4);
        assert_eq!(
            page.rows
                .iter()
                .map(|item| item.title.as_str())
                .collect::<Vec<_>>(),
            ["banana", "cherry"]
        );

        query.sort = Some(QuerySort {
            field: QuerySortField::Category,
            ascending: true,
        });
        query.offset = 0;
        let categories = reader.query_items(&query).unwrap();
        assert_eq!(
            categories
                .rows
                .iter()
                .map(|item| item.title.as_str())
                .collect::<Vec<_>>(),
            ["date", "cherry"]
        );

        query.sort = Some(QuerySort {
            field: QuerySortField::Size,
            ascending: false,
        });
        let by_size = reader.query_items(&query).unwrap();
        assert_eq!(
            by_size
                .rows
                .iter()
                .map(|item| item.title.as_str())
                .collect::<Vec<_>>(),
            ["Apple", "date"]
        );

        query.sort = Some(QuerySort {
            field: QuerySortField::Kind,
            ascending: true,
        });
        let by_kind = reader.query_items(&query).unwrap();
        assert_eq!(
            by_kind
                .rows
                .iter()
                .map(|item| item.title.as_str())
                .collect::<Vec<_>>(),
            ["Apple", "banana"]
        );

        query.sort = Some(QuerySort {
            field: QuerySortField::Source,
            ascending: true,
        });
        let by_source = reader.query_items(&query).unwrap();
        assert_eq!(
            by_source
                .rows
                .iter()
                .map(|item| item.title.as_str())
                .collect::<Vec<_>>(),
            ["Apple", "date"]
        );
    }

    #[test]
    fn localized_category_terms_match_category_and_text_by_or() {
        let (_directory, path) = fixture();
        let connection = Connection::open(&path).unwrap();
        connection
            .execute(
                "INSERT INTO item(zone, title, searchText, kind, category, createdAt) VALUES
                    ('library', 'Q4 bill', '', 'text', 'invoice_receipt', '2026-12-12 18:00:00'),
                    ('library', 'Invoices in text', 'invoices are here', 'text', NULL, '2026-12-12 17:00:00')",
                [],
            )
            .unwrap();
        connection
            .execute("INSERT INTO item_fts(item_fts) VALUES ('rebuild')", [])
            .unwrap();
        let reader = DatabaseReader::open(&path).unwrap();
        let mut query = ItemQuery::new(QueryScope::Zone(Zone::Library), "Invoices", 10);
        query
            .category_keys
            .insert("Invoices".into(), vec!["invoice_receipt".into()]);
        assert_eq!(
            reader
                .query_items(&query)
                .unwrap()
                .rows
                .iter()
                .map(|item| item.title.as_str())
                .collect::<Vec<_>>(),
            ["Q4 bill", "Invoices in text"]
        );
    }

    #[test]
    fn source_filter_is_exact_and_recently_deleted_date_sort_uses_deleted_at() {
        let (_directory, path) = fixture();
        let connection = Connection::open(&path).unwrap();
        connection
            .execute(
                "INSERT INTO item(zone, title, searchText, kind, sourceApp, sourceAppName, createdAt, deletedAt) VALUES
                    ('library', 'Deleted old', '', 'text', 'notes', 'Notes', '2026-12-10 12:00:00', '2026-12-12 12:00:00'),
                    ('library', 'Deleted new', '', 'text', 'notes', 'Notes', '2026-12-09 12:00:00', '2026-12-12 13:00:00'),
                    ('library', 'Other app', '', 'text', 'safari', 'Safari', '2026-12-11 12:00:00', '2026-12-12 14:00:00'),
                    ('library', 'Active notes', '', 'text', 'notes', 'Notes', '2026-12-12 14:00:00', NULL)",
                [],
            )
            .unwrap();
        let reader = DatabaseReader::open(&path).unwrap();

        let mut source_query = ItemQuery::new(QueryScope::Zone(Zone::Library), "", 10);
        source_query.filter.source_app = Some("notes".into());
        assert_eq!(
            reader
                .query_items(&source_query)
                .unwrap()
                .rows
                .iter()
                .map(|item| item.title.as_str())
                .collect::<Vec<_>>(),
            ["Active notes"]
        );

        let mut deleted = ItemQuery::new(QueryScope::RecentlyDeleted, "", 10);
        deleted.sort = Some(QuerySort {
            field: QuerySortField::Date,
            ascending: false,
        });
        assert_eq!(
            reader
                .query_items(&deleted)
                .unwrap()
                .rows
                .iter()
                .map(|item| item.title.as_str())
                .collect::<Vec<_>>(),
            ["Other app", "Deleted new", "Deleted old"]
        );
    }
}
