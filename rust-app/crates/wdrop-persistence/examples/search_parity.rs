//! Compare the Swift ItemSearch cases emitted by Scripts/test-rust-search-parity.sh.
use chrono::DateTime;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, error::Error, io, path::PathBuf};
use uuid::Uuid;
use wdrop_domain::{ItemKind, StorageMode, Zone};
use wdrop_persistence::{
    DatabaseReader, ItemFilter, ItemQuery, QueryScope, QuerySort, QuerySortField,
};

#[derive(Deserialize)]
struct Case {
    name: String,
    query: String,
    zones: Option<Vec<Zone>>,
    deleted: Option<bool>,
    collection: Option<Uuid>,
    category_keys: BTreeMap<String, Vec<String>>,
    kind: Option<ItemKind>,
    storage: Option<StorageMode>,
    source: Option<String>,
    since: Option<i64>,
    category: Option<String>,
    sort: Option<String>,
    ascending: Option<bool>,
    offset: u32,
    limit: u32,
    expected: Value,
}

fn main() -> Result<(), Box<dyn Error>> {
    let path = PathBuf::from(std::env::args_os().nth(1).ok_or("missing fixture path")?);
    let reader = DatabaseReader::open(&path)?;
    reader.ensure_supported_schema(19)?;
    let mut checked = 0;
    for line in io::stdin().lines() {
        let case: Case = serde_json::from_str(&line?)?;
        let scope = match (case.zones, case.collection, case.deleted) {
            (Some(zones), None, None) if zones.len() == 1 => QueryScope::Zone(zones[0]),
            (Some(zones), None, None) => QueryScope::Zones(zones),
            (None, Some(id), None) => QueryScope::Collection(id),
            (None, None, Some(true)) => QueryScope::RecentlyDeleted,
            _ => return Err("invalid fixture scope".into()),
        };
        let mut query = ItemQuery::new(scope, case.query, case.limit);
        query.offset = case.offset;
        query.category_keys = case.category_keys;
        query.filter = ItemFilter {
            kind: case.kind,
            storage: case.storage,
            category: case.category,
            source_app: case.source,
            since: case.since.and_then(|s| DateTime::from_timestamp(s, 0)),
        };
        if let Some(sort) = case.sort {
            let field = match sort.as_str() {
                "date" => QuerySortField::Date,
                "kind" => QuerySortField::Kind,
                "category" => QuerySortField::Category,
                "size" => QuerySortField::Size,
                "title" => QuerySortField::Title,
                "source" => QuerySortField::Source,
                _ => return Err(format!("unknown sort field {sort}").into()),
            };
            query.sort = Some(QuerySort {
                field,
                ascending: case.ascending.ok_or("missing sort direction")?,
            });
        }
        let page = reader.query_items(&query)?;
        let facets = reader.facets(&query)?;
        let actual = json!({
            "ids": page.rows.iter().map(|i| i.row_id).collect::<Vec<_>>(),
            "count": page.total_count,
            "previews": page.rows.iter().map(|i| (i.search_text.len(), u8::from(i.is_text_truncated))).collect::<Vec<_>>(),
            "kinds": facets.kinds,
            "storages": facets.storages,
            "categories": facets.categories,
            "sources": facets.source_apps.iter().map(|app| (&app.bundle_id, app.name.as_deref().unwrap_or_default(), app.count)).collect::<Vec<_>>(),
        });
        if actual != case.expected {
            return Err(format!("{}\nSwift {}\nRust  {actual}", case.name, case.expected).into());
        }
        checked += 1;
    }
    if checked == 0 {
        return Err("empty Swift fixture".into());
    }
    println!("Swift/Rust search parity passed for {checked} cases");
    Ok(())
}
