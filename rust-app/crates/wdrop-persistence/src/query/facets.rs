use super::{ItemQuery, build_query, file_expression, item_kind_value, storage_value, stored_enum};
use crate::{DatabaseReader, PersistenceError};
use rusqlite::{params_from_iter, types::Value};
use wdrop_domain::{ItemKind, StorageMode};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ItemFacets {
    pub kinds: Vec<(ItemKind, u64)>,
    pub storages: Vec<(StorageMode, u64)>,
    pub categories: Vec<(String, u64)>,
    pub source_apps: Vec<SourceAppFacet>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceAppFacet {
    pub bundle_id: String,
    pub name: Option<String>,
    pub count: u64,
}

impl DatabaseReader {
    /// Each menu ignores its own selection, but respects the scope, search, date
    /// and other selections over the entire result set, including later pages.
    pub fn facets(&self, query: &ItemQuery) -> Result<ItemFacets, PersistenceError> {
        let schema = &self.query_schema;
        let built = build_query(query, schema)?;
        let (kind, category, members) = if schema.has_item_column("parentRowID") {
            (
                "COALESCE(child.kind, item.kind)",
                "CASE WHEN child.rowID IS NULL THEN item.category ELSE child.category END",
                "LEFT JOIN item child ON child.parentRowID = item.rowID
                    AND (child.deletedAt IS NULL) = (item.deletedAt IS NULL)",
            )
        } else {
            ("item.kind", "item.category", "")
        };

        // Match kind and category on a single member. COUNT(DISTINCT parent_id)
        // lets a stack contribute once per value even when several files match.
        let sql = format!(
            "WITH members AS (
                SELECT item.rowID AS parent_id, {kind} AS kind, {category} AS category,
                    CASE WHEN {file} THEN item.storage END AS storage,
                    item.sourceApp AS source, item.sourceAppName AS name
                {from} {members} WHERE {conditions}
            ), choices(kind, storage, category, source) AS (VALUES (?, ?, ?, ?)),
            matches AS MATERIALIZED (
                SELECT m.*,
                    c.kind IS NULL OR m.kind = c.kind AS kind_ok,
                    c.storage IS NULL OR m.storage = c.storage AS storage_ok,
                    c.category IS NULL OR m.category = c.category AS category_ok,
                    c.source IS NULL OR m.source = c.source AS source_ok
                FROM members m CROSS JOIN choices c
            )
            SELECT 'kind' AS dimension, kind AS value, NULL AS name, COUNT(DISTINCT parent_id) AS total
                FROM matches WHERE storage_ok AND category_ok AND source_ok GROUP BY kind
            UNION ALL
            SELECT 'storage', storage, NULL, COUNT(DISTINCT parent_id)
                FROM matches WHERE kind_ok AND category_ok AND source_ok AND storage IS NOT NULL GROUP BY storage
            UNION ALL
            SELECT 'category', category, NULL, COUNT(DISTINCT parent_id)
                FROM matches WHERE kind_ok AND storage_ok AND source_ok AND category IS NOT NULL GROUP BY category
            UNION ALL
            SELECT 'source', source, MAX(name),
                COUNT(DISTINCT parent_id) FILTER (WHERE kind_ok AND storage_ok AND category_ok) AS total
                FROM matches WHERE source IS NOT NULL GROUP BY source HAVING total > 0
            ORDER BY total DESC, value ASC",
            file = file_expression(schema),
            from = built.from,
            conditions = built.where_sql(),
        );
        let filter = &query.filter;
        let mut arguments = built.arguments;
        arguments.extend([
            Value::from(filter.kind.map(|value| item_kind_value(value).to_owned())),
            Value::from(filter.storage.map(|value| storage_value(value).to_owned())),
            Value::from(filter.category.clone()),
            Value::from(filter.source_app.clone()),
        ]);
        let mut statement = self.connection.prepare(&sql)?;
        let mut rows = statement.query(params_from_iter(arguments))?;
        let mut facets = ItemFacets::default();
        while let Some(row) = rows.next()? {
            let count = super::count_value(row.get(3)?)?;
            match row.get::<_, String>(0)?.as_str() {
                "kind" => facets.kinds.push((stored_enum(row, 1)?, count)),
                "storage" => facets.storages.push((stored_enum(row, 1)?, count)),
                "category" => facets.categories.push((row.get(1)?, count)),
                "source" => facets.source_apps.push(SourceAppFacet {
                    bundle_id: row.get(1)?,
                    name: row.get(2)?,
                    count,
                }),
                _ => unreachable!("unknown facet dimension"),
            }
        }
        Ok(facets)
    }
}
