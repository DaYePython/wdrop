use crate::reader::{ItemSummary, PersistenceError, QuerySchema};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params_from_iter, types::Value};
use serde::de::{DeserializeOwned, value::StrDeserializer};
use std::collections::BTreeMap;
use unicode_segmentation::UnicodeSegmentation;
use uuid::Uuid;
use wdrop_domain::{AgentSearchConstraints, AgentVisibility, ItemKind, StorageMode, Zone};

mod facets;
pub use facets::{ItemFacets, SourceAppFacet};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum QueryScope {
    Zone(Zone),
    Zones(Vec<Zone>),
    RecentlyDeleted,
    Collection(Uuid),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ItemFilter {
    pub kind: Option<ItemKind>,
    pub storage: Option<StorageMode>,
    pub source_app: Option<String>,
    pub category: Option<String>,
    /// UTC date; GRDB stores `Date` as `yyyy-MM-dd HH:mm:ss.SSS` text.
    pub since: Option<DateTime<Utc>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QuerySortField {
    Date,
    Title,
    Size,
    Kind,
    Category,
    Source,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QuerySort {
    pub field: QuerySortField,
    pub ascending: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ItemQuery {
    pub query: String,
    pub scope: QueryScope,
    pub filter: ItemFilter,
    pub sort: Option<QuerySort>,
    pub limit: u32,
    pub offset: u32,
    /// Terms mapped to localized category names by the UI layer.
    pub category_keys: BTreeMap<String, Vec<String>>,
    /// Extra visibility and cursor constraints used by the local Agent.
    pub agent: Option<AgentSearchConstraints>,
}

impl ItemQuery {
    pub fn new(scope: QueryScope, query: impl Into<String>, limit: u32) -> Self {
        Self {
            query: query.into(),
            scope,
            filter: ItemFilter::default(),
            sort: None,
            limit,
            offset: 0,
            category_keys: BTreeMap::new(),
            agent: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ItemQueryPage {
    pub rows: Vec<ItemSummary>,
    pub total_count: u64,
}

#[derive(Debug)]
struct BuiltQuery {
    from: String,
    conditions: Vec<String>,
    arguments: Vec<Value>,
    full_text_pattern: Option<String>,
    recently_deleted: bool,
}

impl BuiltQuery {
    fn where_sql(&self) -> String {
        self.conditions.join(" AND ")
    }

    fn order_sql(&self, query: &ItemQuery, schema: &QuerySchema) -> String {
        if let Some(sort) = query.sort {
            let direction = if sort.ascending { "ASC" } else { "DESC" };
            let tiebreak = "item.createdAt DESC, item.rowID DESC";
            return match sort.field {
                QuerySortField::Date => {
                    let column = if self.recently_deleted {
                        "item.deletedAt"
                    } else {
                        "item.createdAt"
                    };
                    format!("{column} {direction}, item.rowID {direction}")
                }
                QuerySortField::Title => {
                    format!("item.title COLLATE NOCASE {direction}, {tiebreak}")
                }
                QuerySortField::Size => {
                    format!("{} {direction}, {tiebreak}", size_expression(schema))
                }
                QuerySortField::Kind => format!(
                    "CASE item.kind {} END {direction}, {tiebreak}",
                    item_kind_order()
                ),
                QuerySortField::Category => {
                    format!("item.category IS NULL ASC, item.category {direction}, {tiebreak}")
                }
                QuerySortField::Source => format!(
                    "item.sourceAppName IS NULL ASC, item.sourceAppName COLLATE NOCASE {direction}, {tiebreak}"
                ),
            };
        }

        if self.full_text_pattern.is_some() {
            format!(
                "bm25(item_fts, {}) / (1.0 + (julianday('now') - julianday(item.createdAt)) / 30.0)",
                schema.fts_weights()
            )
        } else {
            "item.createdAt DESC, item.rowID DESC".to_owned()
        }
    }
}

pub(super) fn count_value(count: i64) -> Result<u64, PersistenceError> {
    u64::try_from(count).map_err(|_| PersistenceError::InvalidCount(count))
}

pub(super) fn query_items(
    connection: &Connection,
    schema: &QuerySchema,
    query: &ItemQuery,
) -> Result<ItemQueryPage, PersistenceError> {
    let mut built = build_query(query, schema)?;
    built.apply_filters(query, schema);
    let where_sql = built.where_sql();
    let count_sql = format!("SELECT COUNT(*) {} WHERE {}", built.from, where_sql);
    let total_count: i64 = connection.query_row(
        &count_sql,
        params_from_iter(built.arguments.iter()),
        |row| row.get(0),
    )?;
    let total_count = count_value(total_count)?;

    let order = built.order_sql(query, schema);
    let select_sql =
        if query.agent.is_some() && query.sort.is_none() && built.full_text_pattern.is_some() {
            format!(
                "WITH ranked AS MATERIALIZED (
                SELECT item.rowID AS _rowID, item.createdAt AS _createdAt, {order} AS _score
                {from} WHERE {where_sql}
                ORDER BY _score, _createdAt DESC, _rowID DESC LIMIT ? OFFSET ?
            )
            SELECT {columns} FROM ranked JOIN item ON item.rowID = ranked._rowID
            ORDER BY ranked._score, ranked._createdAt DESC, ranked._rowID DESC",
                from = built.from,
                columns = summary_columns(schema),
            )
        } else {
            format!(
                "WITH page AS MATERIALIZED (
            SELECT item.rowID AS _rowID, ROW_NUMBER() OVER (ORDER BY {order}) AS _ordinal
            {from}
            WHERE {where_sql}
            ORDER BY {order}
            LIMIT ? OFFSET ?
        )
        SELECT {columns}
        FROM page JOIN item ON item.rowID = page._rowID
        ORDER BY page._ordinal",
                from = built.from,
                columns = summary_columns(schema),
            )
        };
    let effective_offset = query
        .agent
        .as_ref()
        .map_or(query.offset, |agent| agent.offset.max(query.offset));
    let mut arguments = built.arguments;
    arguments.push(Value::Integer(i64::from(query.limit)));
    arguments.push(Value::Integer(i64::from(effective_offset)));
    let mut statement = connection.prepare(&select_sql)?;
    let rows = statement.query_map(params_from_iter(arguments.iter()), read_summary)?;
    Ok(ItemQueryPage {
        rows: rows.collect::<Result<Vec<_>, _>>()?,
        total_count,
    })
}

pub(super) fn stack_members(
    connection: &Connection,
    schema: &QuerySchema,
    parent_row_id: i64,
) -> Result<Vec<ItemSummary>, PersistenceError> {
    if !schema.has_item_column("parentRowID") {
        return Ok(Vec::new());
    }
    // Before v2, the presence of children identified a stack.
    let parent_check = if schema.has_item_column("isStack") {
        "AND parent.isStack = 1"
    } else {
        ""
    };
    let sql = format!(
        "SELECT {columns} FROM item JOIN item parent ON parent.rowID = item.parentRowID
         WHERE parent.rowID = ? AND parent.deletedAt IS NULL {parent_check}
           AND item.deletedAt IS NULL ORDER BY item.rowID ASC",
        columns = summary_columns(schema),
    );
    let mut statement = connection.prepare(&sql)?;
    let rows = statement.query_map([parent_row_id], read_summary)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

fn stack_expression(schema: &QuerySchema) -> &'static str {
    if schema.has_item_column("isStack") {
        "item.isStack = 1"
    } else if schema.has_item_column("parentRowID") {
        "EXISTS (SELECT 1 FROM item member WHERE member.parentRowID = item.rowID)"
    } else {
        "0"
    }
}

fn file_expression(schema: &QuerySchema) -> String {
    format!(
        "(item.storage != 'copy' OR item.blobHash IS NOT NULL OR {})",
        stack_expression(schema)
    )
}

fn summary_columns(schema: &QuerySchema) -> String {
    let id = if schema.has_item_column("id") {
        "item.id"
    } else {
        "NULL"
    };
    let renamed = if schema.has_item_column("isRenamed") {
        "item.isRenamed"
    } else {
        "0"
    };
    let preview_only = if schema.has_item_column("isPreviewOnly") {
        "item.isPreviewOnly"
    } else {
        "0"
    };
    format!(
        "item.rowID, {id} AS itemUUID, item.zone, item.title, substr(item.searchText, 1, 1001) AS searchPreview,
         item.sourceAppName, item.sourceApp, item.kind, item.isSensitive,
         {renamed} AS isRenamed, {preview_only} AS isPreviewOnly,
         {display_size} AS displaySize,
         CAST(item.createdAt AS TEXT) AS createdAt,
         wdrop_grapheme_count(item.searchText) AS textCharacterCount,
         item.category, {stack} AS isStack, {file} AS isFile, item.byteSize, item.storage",
        display_size = size_expression(schema),
        stack = stack_expression(schema),
        file = file_expression(schema),
    )
}

impl crate::DatabaseReader {
    pub fn item_summary(&self, row_id: i64, id: Uuid) -> Result<ItemSummary, PersistenceError> {
        let columns = summary_columns(&self.query_schema);
        Ok(self.connection.query_row(
            &format!("SELECT {columns} FROM item WHERE rowID = ? AND id = ?"),
            rusqlite::params![row_id, id.as_bytes()],
            read_summary,
        )?)
    }

    pub fn item_summary_by_row(&self, row_id: i64) -> Result<ItemSummary, PersistenceError> {
        if self.query_schema.has_item_column("id") {
            let id_present = self
                .connection
                .query_row(
                    "SELECT id IS NOT NULL FROM item WHERE rowID = ?",
                    [row_id],
                    |row| row.get::<_, bool>(0),
                )
                .optional()?;
            if id_present != Some(false) {
                return Err(PersistenceError::ItemUnavailable);
            }
        }
        let columns = summary_columns(&self.query_schema);
        Ok(self.connection.query_row(
            &format!("SELECT {columns} FROM item WHERE rowID = ?"),
            [row_id],
            read_summary,
        )?)
    }
}

fn stored_enum<T: DeserializeOwned>(row: &Row<'_>, index: usize) -> rusqlite::Result<T> {
    let raw = row.get_ref(index)?.as_str()?;
    T::deserialize(StrDeserializer::<serde::de::value::Error>::new(raw)).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

fn read_summary(row: &Row<'_>) -> rusqlite::Result<ItemSummary> {
    let mut search_text: String = row.get("searchPreview")?;
    let is_text_truncated = search_text.chars().nth(1_000).is_some();
    if is_text_truncated {
        // Swift ItemRow takes one extra scalar and drops its whole character.
        if let Some((end, _)) = search_text.grapheme_indices(true).next_back() {
            search_text.truncate(end);
        }
    }
    let character_count: i64 = row.get("textCharacterCount")?;
    let text_character_count = usize::try_from(character_count)
        .map_err(|_| rusqlite::types::FromSqlError::OutOfRange(character_count))?;
    Ok(ItemSummary {
        row_id: row.get("rowID")?,
        id: row
            .get::<_, Option<[u8; 16]>>("itemUUID")?
            .map(Uuid::from_bytes),
        zone: stored_enum(row, row.as_ref().column_index("zone")?)?,
        title: row.get("title")?,
        search_text,
        text_character_count,
        source_app_name: row.get("sourceAppName")?,
        source_app: row.get("sourceApp")?,
        kind: row.get("kind")?,
        category: row.get("category")?,
        is_stack: row.get("isStack")?,
        is_file: row.get("isFile")?,
        byte_size: row.get("byteSize")?,
        storage: stored_enum(row, row.as_ref().column_index("storage")?)?,
        is_sensitive: row.get("isSensitive")?,
        is_renamed: row.get("isRenamed")?,
        is_preview_only: row.get("isPreviewOnly")?,
        display_size: row.get("displaySize")?,
        created_at: row.get("createdAt")?,
        is_text_truncated,
    })
}

fn build_query(query: &ItemQuery, schema: &QuerySchema) -> Result<BuiltQuery, PersistenceError> {
    if matches!(query.scope, QueryScope::Collection(_)) && !schema.has_collection_tables() {
        return Err(PersistenceError::UnsupportedCollectionScope);
    }
    let mut long_terms = Vec::new();
    let mut short_terms = Vec::new();
    let mut category_terms = BTreeMap::new();
    for term in query.query.split_whitespace() {
        if let Some(keys) = query
            .category_keys
            .get(term)
            .filter(|keys| !keys.is_empty())
        {
            category_terms.insert(term, keys);
            continue;
        }
        if term.graphemes(true).count() >= 3 {
            long_terms.push(term);
        } else {
            short_terms.push(term);
        }
    }
    let full_text_pattern = if long_terms.is_empty() {
        None
    } else {
        Some(
            long_terms
                .iter()
                .map(|term| quote_fts_term(term))
                .collect::<Vec<_>>()
                .join(" AND "),
        )
    };

    let mut from = "FROM item".to_owned();
    let mut conditions = Vec::new();
    let mut arguments = Vec::new();
    let recently_deleted = matches!(query.scope, QueryScope::RecentlyDeleted);
    match &query.scope {
        QueryScope::Zone(zone) => {
            conditions.push("item.zone = ? AND item.deletedAt IS NULL".to_owned());
            arguments.push(Value::Text(zone.as_db_value().to_owned()));
        }
        QueryScope::Zones(zones) => {
            if zones.is_empty() {
                conditions.push("0".to_owned());
            } else {
                let placeholders = placeholders(zones.len());
                conditions.push(format!(
                    "item.zone IN ({placeholders}) AND item.deletedAt IS NULL"
                ));
                let mut values = zones
                    .iter()
                    .map(|zone| zone.as_db_value())
                    .collect::<Vec<_>>();
                values.sort_unstable();
                arguments.extend(values.into_iter().map(|zone| Value::Text(zone.to_owned())));
            }
        }
        QueryScope::RecentlyDeleted => {
            conditions.push("item.zone = ? AND item.deletedAt IS NOT NULL".to_owned());
            arguments.push(Value::Text(Zone::Library.as_db_value().to_owned()));
        }
        QueryScope::Collection(id) => {
            conditions.push(
                "item.zone = ? AND item.deletedAt IS NULL AND item.rowID IN (
                    SELECT collectionItem.itemRowID FROM collectionItem
                    JOIN itemCollection ON itemCollection.rowID = collectionItem.collectionRowID
                    WHERE itemCollection.id = ?
                )"
                .to_owned(),
            );
            arguments.push(Value::Text(Zone::Library.as_db_value().to_owned()));
            arguments.push(Value::Blob(id.as_bytes().to_vec()));
        }
    }
    if schema.has_item_column("parentRowID") {
        conditions.push("item.parentRowID IS NULL".to_owned());
    }

    if let Some(agent) = &query.agent {
        let (visibility, visibility_arguments) =
            agent_visibility_condition("item", &agent.visibility);
        conditions.push(visibility);
        arguments.extend(visibility_arguments);
        if let Some(source) = &agent.source_app {
            conditions.push(
                "(item.sourceApp = ? COLLATE NOCASE OR item.sourceAppName = ? COLLATE NOCASE)"
                    .to_owned(),
            );
            arguments.push(Value::Text(source.clone()));
            arguments.push(Value::Text(source.clone()));
        }
        if let Some(until) = agent.until {
            conditions.push("item.createdAt <= ?".to_owned());
            arguments.push(Value::Text(timestamp(until)));
        }
        if let Some((date, row_id)) = agent.before {
            conditions
                .push("(item.createdAt < ? OR (item.createdAt = ? AND item.rowID < ?))".to_owned());
            arguments.push(Value::Text(timestamp(date)));
            arguments.push(Value::Text(timestamp(date)));
            arguments.push(Value::Integer(row_id));
        }
    }

    for term in short_terms {
        conditions.push(short_term_condition(schema));
        let pattern = Value::Text(format!("%{}%", escape_like(term)));
        arguments.extend((0..short_search_column_count(schema)).map(|_| pattern.clone()));
    }

    for (term, keys) in category_terms {
        let category_slots = placeholders(keys.len());
        let category_match = if schema.has_item_column("parentRowID") {
            format!(
                "(item.category IN ({category_slots}) OR EXISTS (
                    SELECT 1 FROM item child WHERE child.parentRowID = item.rowID
                        AND (child.deletedAt IS NULL) = (item.deletedAt IS NULL)
                        AND child.category IN ({category_slots})
                ))"
            )
        } else {
            format!("item.category IN ({category_slots})")
        };
        if term.graphemes(true).count() >= 3 {
            conditions.push(format!(
                "(item.rowID IN (SELECT rowid FROM item_fts WHERE item_fts MATCH ?) OR {category_match})"
            ));
            arguments.push(Value::Text(quote_fts_term(term)));
        } else {
            conditions.push(format!(
                "({} OR {category_match})",
                short_term_condition(schema)
            ));
            let pattern = Value::Text(format!("%{}%", escape_like(term)));
            arguments.extend((0..short_search_column_count(schema)).map(|_| pattern.clone()));
        }
        arguments.extend(keys.iter().cloned().map(Value::Text));
        if schema.has_item_column("parentRowID") {
            arguments.extend(keys.iter().cloned().map(Value::Text));
        }
    }

    if let Some(since) = query.filter.since {
        conditions.push("item.createdAt >= ?".to_owned());
        arguments.push(Value::Text(
            since.format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
        ));
    }

    if let Some(pattern) = &full_text_pattern {
        from = "FROM item_fts JOIN item ON item.rowID = item_fts.rowid".to_owned();
        conditions.insert(0, "item_fts MATCH ?".to_owned());
        arguments.insert(0, Value::Text(pattern.clone()));
    }
    Ok(BuiltQuery {
        from,
        conditions,
        arguments,
        full_text_pattern,
        recently_deleted,
    })
}

impl BuiltQuery {
    fn apply_filters(&mut self, query: &ItemQuery, schema: &QuerySchema) {
        let filter = &query.filter;
        let conditions = &mut self.conditions;
        let arguments = &mut self.arguments;
        let mut member_conditions = Vec::new();
        let mut member_arguments = Vec::new();
        if let Some(kind) = filter.kind {
            member_conditions.push("kind = ?".to_owned());
            member_arguments.push(Value::Text(item_kind_value(kind).to_owned()));
        }
        if let Some(category) = &filter.category {
            member_conditions.push("category = ?".to_owned());
            member_arguments.push(Value::Text(category.clone()));
        } else if let Some(agent) = &query.agent
            && !agent.category_keys.is_empty()
        {
            let slots = placeholders(agent.category_keys.len());
            member_conditions.push(format!("category IN ({slots})"));
            member_arguments.extend(agent.category_keys.iter().cloned().map(Value::Text));
        }
        if !member_conditions.is_empty() {
            let base = member_conditions.join(" AND ");
            let parent_match = base
                .replace("kind = ?", "item.kind = ?")
                .replace("category ", "item.category ");
            if schema.has_item_column("parentRowID") {
                let stack_test = stack_expression(schema);
                let child_match = base
                    .replace("kind = ?", "child.kind = ?")
                    .replace("category ", "child.category ");
                conditions.push(format!(
                    "((NOT ({stack_test}) AND {parent_match}) OR EXISTS (
                    SELECT 1 FROM item child WHERE child.parentRowID = item.rowID
                        AND {child_match}
                        AND (child.deletedAt IS NULL) = (item.deletedAt IS NULL)
                ))"
                ));
                arguments.extend(member_arguments.iter().cloned());
                arguments.extend(member_arguments);
            } else {
                conditions.push(parent_match);
                arguments.extend(member_arguments);
            }
        }
        if let Some(storage) = filter.storage {
            conditions.push(format!("item.storage = ? AND {}", file_expression(schema)));
            arguments.push(Value::Text(storage_value(storage).to_owned()));
        }
        if let Some(source_app) = &filter.source_app {
            conditions.push("item.sourceApp = ?".to_owned());
            arguments.push(Value::Text(source_app.clone()));
        }
    }
}

pub(super) fn agent_visibility_condition(
    alias: &str,
    visibility: &AgentVisibility,
) -> (String, Vec<Value>) {
    let (row, arguments) = agent_row_condition(alias, visibility);
    let (member, member_arguments) = agent_row_condition("protectedMember", visibility);
    (
        format!(
            "{row} AND ({alias}.isStack = 0 OR NOT EXISTS (
                SELECT 1 FROM item protectedMember
                WHERE protectedMember.parentRowID = {alias}.rowID AND NOT ({member})
            ))"
        ),
        arguments.into_iter().chain(member_arguments).collect(),
    )
}

pub(super) fn agent_visibility_condition_including_parent(
    alias: &str,
    visibility: &AgentVisibility,
) -> (String, Vec<Value>) {
    let (row, arguments) = agent_visibility_condition(alias, visibility);
    let (parent, parent_arguments) = agent_visibility_condition("parent", visibility);
    (
        format!(
            "{row} AND ({alias}.parentRowID IS NULL OR EXISTS (
                SELECT 1 FROM item parent
                WHERE parent.rowID = {alias}.parentRowID AND {parent}
            ))"
        ),
        arguments.into_iter().chain(parent_arguments).collect(),
    )
}

pub(super) fn agent_row_condition(
    alias: &str,
    visibility: &AgentVisibility,
) -> (String, Vec<Value>) {
    let mut clauses = vec![
        format!("{alias}.deletedAt IS NULL"),
        format!("{alias}.isSensitive = 0"),
    ];
    let mut arguments = Vec::new();
    if let Some(zones) = &visibility.zones {
        if zones.is_empty() {
            return ("0".to_owned(), arguments);
        }
        let marks = placeholders(zones.len());
        clauses.push(format!("{alias}.zone IN ({marks})"));
        arguments.extend(
            zones
                .iter()
                .map(|zone| Value::Text(zone.as_db_value().to_owned())),
        );
    }
    if let Some(since) = visibility.clipboard_since {
        clauses.push(format!(
            "({alias}.zone != 'clipboard' OR COALESCE({alias}.addedAt, {alias}.createdAt) >= ?)"
        ));
        arguments.push(Value::Text(timestamp(since)));
    }
    if !visibility.excluded_apps.is_empty() {
        let excluded_json =
            serde_json::to_string(&visibility.excluded_apps.iter().collect::<Vec<_>>())
                .unwrap_or_else(|_| "[]".to_owned());
        clauses.push(format!("NOT wdrop_app_excluded({alias}.sourceApp, ?)"));
        arguments.push(Value::Text(excluded_json.clone()));
        let has_legacy = visibility
            .excluded_apps
            .iter()
            .any(|app| app.to_ascii_lowercase().starts_with("agent."));
        if has_legacy {
            clauses.push(format!(
                "NOT wdrop_app_excluded({alias}.legacyAgentSource, ?)"
            ));
            arguments.push(Value::Text(excluded_json));
        }
    }
    if !visibility.excluded_collections.is_empty() {
        let marks = placeholders(visibility.excluded_collections.len());
        clauses.push(format!(
            "NOT EXISTS (
                SELECT 1 FROM collectionItem
                JOIN itemCollection ON itemCollection.rowID = collectionItem.collectionRowID
                WHERE collectionItem.itemRowID = {alias}.rowID
                  AND itemCollection.id IN ({marks})
            )"
        ));
        arguments.extend(
            visibility
                .excluded_collections
                .iter()
                .map(|id| Value::Blob(id.as_bytes().to_vec())),
        );
    }
    (clauses.join(" AND "), arguments)
}

fn timestamp(seconds: f64) -> String {
    chrono::DateTime::<Utc>::from_timestamp_millis((seconds * 1000.0).round() as i64)
        .unwrap_or_default()
        .format("%Y-%m-%d %H:%M:%S%.3f")
        .to_string()
}

fn short_search_column_count(schema: &QuerySchema) -> usize {
    3 + usize::from(schema.has_item_column("recognizedText"))
}

fn short_term_condition(schema: &QuerySchema) -> String {
    let mut columns = vec!["item.title", "item.searchText", "item.sourceAppName"];
    if schema.has_item_column("recognizedText") {
        columns.push("item.recognizedText");
    }
    format!(
        "({})",
        columns
            .into_iter()
            .map(|column| format!(r"{column} LIKE ? ESCAPE '\'"))
            .collect::<Vec<_>>()
            .join(" OR ")
    )
}

fn size_expression(schema: &QuerySchema) -> String {
    if schema.has_item_rep_size() {
        "COALESCE(item.byteSize, (SELECT totalBytes FROM itemRepSize WHERE itemRowID = item.rowID), 0)"
            .to_owned()
    } else if schema.has_representation() {
        "COALESCE(item.byteSize, (SELECT SUM(length(data)) FROM representation WHERE itemRowID = item.rowID), 0)"
            .to_owned()
    } else {
        "COALESCE(item.byteSize, 0)".to_owned()
    }
}

fn escape_like(term: &str) -> String {
    term.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn quote_fts_term(term: &str) -> String {
    format!("\"{}\"", term.replace('"', "\"\""))
}

fn placeholders(count: usize) -> String {
    std::iter::repeat_n("?", count)
        .collect::<Vec<_>>()
        .join(",")
}

fn item_kind_order() -> String {
    [
        "image",
        "video",
        "audio",
        "pdf",
        "document",
        "spreadsheet",
        "presentation",
        "code",
        "archive",
        "installer",
        "app",
        "folder",
        "text",
        "richText",
        "link",
        "color",
        "file",
    ]
    .iter()
    .enumerate()
    .map(|(index, kind)| format!("WHEN '{kind}' THEN {index}"))
    .collect::<Vec<_>>()
    .join(" ")
}

fn item_kind_value(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Image => "image",
        ItemKind::Video => "video",
        ItemKind::Audio => "audio",
        ItemKind::Pdf => "pdf",
        ItemKind::Document => "document",
        ItemKind::Spreadsheet => "spreadsheet",
        ItemKind::Presentation => "presentation",
        ItemKind::Code => "code",
        ItemKind::Archive => "archive",
        ItemKind::Installer => "installer",
        ItemKind::App => "app",
        ItemKind::Folder => "folder",
        ItemKind::Text => "text",
        ItemKind::RichText => "richText",
        ItemKind::Link => "link",
        ItemKind::Color => "color",
        ItemKind::File => "file",
    }
}

fn storage_value(storage: StorageMode) -> &'static str {
    match storage {
        StorageMode::Reference => "reference",
        StorageMode::Copy => "copy",
        StorageMode::Moved => "moved",
    }
}
