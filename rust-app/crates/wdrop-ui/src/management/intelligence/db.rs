use super::{
    Platform, Pref,
    catalog::Catalog,
    client::{Decision, QUESTION},
    enabled, excerpt_length, threshold,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Result, TransactionBehavior, params};
use serde_json::{Value, json};
use std::path::Path;

pub(super) const ZONES: [(&str, &str, &str); 3] = [
    (
        "Clipboard",
        Pref::CLASSIFICATION_CLIPBOARD,
        Pref::CLASSIFICATION_CLIPBOARD_SINCE,
    ),
    (
        "Shelf",
        Pref::CLASSIFICATION_SHELF,
        Pref::CLASSIFICATION_SHELF_SINCE,
    ),
    (
        "Library",
        Pref::CLASSIFICATION_LIBRARY,
        Pref::CLASSIFICATION_LIBRARY_SINCE,
    ),
];

pub(super) fn open(path: &Path, write: bool) -> Result<Connection> {
    let flag = if write {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    Connection::open_with_flags(path, flag)
}

#[derive(Clone, PartialEq)]
pub(super) struct Scope {
    since: [Option<f64>; 3],
    ignored: String,
    pub length: usize,
    epoch: i64,
}

impl Scope {
    pub fn load() -> Self {
        let start = Platform::preference_double(Pref::CLASSIFICATION_ENABLED_SINCE, 0.);
        let since = ZONES.map(|(_, key, since)| {
            let included = Platform::preference_bool(key, key != Pref::CLASSIFICATION_CLIPBOARD);
            included.then(|| start.max(Platform::preference_double(since, 0.)))
        });
        let ignored = json!(Platform::clipboard_preferences().clipboard_ignored_apps).to_string();
        Self {
            since,
            ignored,
            length: excerpt_length(),
            epoch: epoch(),
        }
    }

    pub fn current(&self) -> bool {
        enabled() && *self == Self::load()
    }
}

pub(super) fn epoch() -> i64 {
    Platform::preference_integer(Pref::CLASSIFICATION_REQUEST_EPOCH, 0)
}

// A NULL timestamp disables the whole zone, including explicit requests. All entry points
// share the same privacy predicate, including the final write after a network round trip.
const ELIGIBLE: &str = "deletedAt IS NULL AND isStack = 0 AND isSensitive = 0 AND kind != 'image'
    AND categorySource IS NOT 'manual'
    AND NOT (zone = 'clipboard' AND kind IN ('text','richText') AND length(trim(searchText)) < 8)
    AND (sourceApp IS NULL OR sourceApp NOT IN (SELECT value FROM json_each(?4)))
    AND CASE zone WHEN 'clipboard' THEN ?1 WHEN 'shelf' THEN ?2 WHEN 'library' THEN ?3 END IS NOT NULL";
const NEW: &str =
    "classifiedAt IS NULL AND categorySource IS NULL AND classificationRequest IS NULL";
const PENDING: &str = "(extractedAt IS NOT NULL OR (blobHash IS NULL AND bookmark IS NULL))
    AND (classificationRequest IS NOT NULL OR (classifiedAt IS NULL AND categorySource IS NULL
      AND COALESCE(addedAt, createdAt) >= strftime('%Y-%m-%d %H:%M:%f',
      CASE zone WHEN 'clipboard' THEN ?1 WHEN 'shelf' THEN ?2 WHEN 'library' THEN ?3 END, 'unixepoch')))";
const COLUMNS: &str = "id, classificationRequest, title, kind, byteSize, sourceAppName,
    CASE WHEN storage = 'copy' AND blobHash IS NULL THEN substr(searchText,1,?5)
      WHEN instr(ltrim(searchText,char(10)),char(10)) > 0 THEN
        substr(ltrim(searchText,char(10)), instr(ltrim(searchText,char(10)),char(10))+1, ?5) END,
    (storage != 'copy' OR blobHash IS NOT NULL) AND extractedAt IS NULL,
    contentHash, blobHash, classificationForcesRequest";

#[derive(PartialEq)]
pub(super) struct Item {
    pub id: Vec<u8>,
    request: Option<String>,
    pub state: Value,
    extracting: bool,
    content: Option<String>,
    blob: Option<String>,
    forced: bool,
}

impl Item {
    fn read(row: &rusqlite::Row<'_>) -> Result<Self> {
        let mut title: String = row.get(2)?;
        let kind: String = row.get(3)?;
        let mut excerpt: Option<String> = row.get(6)?;
        if kind == "link" {
            // Link query parameters and fragments may contain access tokens.
            for text in std::iter::once(&mut title).chain(excerpt.iter_mut()) {
                if let Some(index) = text.find(['?', '#']) {
                    text.truncate(index);
                }
            }
        }
        let mut state = json!({"name": title, "kind": kind});
        if let Some(size) = row.get::<_, Option<i64>>(4)? {
            state["size_bytes"] = json!(size);
        }
        if let Some(app) = row.get::<_, Option<String>>(5)? {
            state["source_app"] = json!(app);
        }
        if let Some(text) = excerpt.filter(|s| !s.is_empty()) {
            state["text_excerpt"] = json!(text);
        }
        Ok(Self {
            id: row.get(0)?,
            request: row.get(1)?,
            state,
            extracting: row.get(7)?,
            content: row.get(8)?,
            blob: row.get(9)?,
            forced: row.get(10)?,
        })
    }
}

pub(super) fn next(db: &Connection, scope: &Scope) -> Result<Option<Item>> {
    let [clipboard, shelf, library] = scope.since;
    db.query_row(
        &format!(
            "SELECT {COLUMNS} FROM item WHERE {ELIGIBLE} AND {PENDING}
        ORDER BY createdAt DESC, rowID DESC LIMIT 1"
        ),
        params![
            clipboard,
            shelf,
            library,
            scope.ignored,
            scope.length as i64
        ],
        Item::read,
    )
    .optional()
}

pub(super) fn samples(db: &Connection, scope: &Scope, overlap: bool) -> Result<Vec<Item>> {
    let [clipboard, shelf, library] = scope.since;
    let condition = if overlap {
        "categorySource='jev' AND category != 'other'"
    } else {
        "classifiedAt IS NOT NULL AND (category IS NULL OR category='other')"
    };
    let mut query = db.prepare(&format!(
        "SELECT {COLUMNS} FROM item WHERE {ELIGIBLE} AND {condition}
        ORDER BY createdAt DESC, rowID DESC LIMIT ?6"
    ))?;
    query
        .query_map(
            params![
                clipboard,
                shelf,
                library,
                scope.ignored,
                scope.length as i64,
                if overlap { 20 } else { 60 }
            ],
            Item::read,
        )?
        .collect()
}

pub(super) fn reuse(
    db: &Connection,
    item: &Item,
    choices: &[(String, String)],
) -> Result<Option<Decision>> {
    if item.forced || (item.content.is_none() && item.blob.is_none()) {
        return Ok(None);
    }
    let found = db
        .query_row(
            "SELECT category,categoryConfidence,categoryModel FROM item
        WHERE categorySource='jev' AND category IS NOT NULL AND id != ?1
        AND (contentHash IN (?2,?3) OR blobHash IN (?2,?3)) ORDER BY classifiedAt DESC LIMIT 1",
            params![item.id, item.content, item.blob],
            |row| {
                Ok(Decision {
                    choice: row.get(0)?,
                    confidence: row.get::<_, Option<f64>>(1)?.unwrap_or(0.),
                    model: row.get(2)?,
                    tokens: None,
                })
            },
        )
        .optional()?;
    Ok(
        found
            .filter(|d| d.confidence >= threshold() && choices.iter().any(|(k, _)| *k == d.choice)),
    )
}

// Compare the actual approved payload as well as the request token. An edit
// can leave the row eligible and keep the same request token.
pub(super) fn matches_request(db: &Connection, scope: &Scope, item: &Item) -> Result<bool> {
    let [clipboard, shelf, library] = scope.since;
    let current = db
        .query_row(
            &format!("SELECT {COLUMNS} FROM item WHERE id=?6 AND {ELIGIBLE} AND {PENDING}"),
            params![
                clipboard,
                shelf,
                library,
                scope.ignored,
                scope.length as i64,
                item.id
            ],
            Item::read,
        )
        .optional()?;
    Ok(current.as_ref() == Some(item))
}

pub(super) fn save(
    db: &Connection,
    scope: &Scope,
    item: &Item,
    answer: Option<&Decision>,
    cutoff: f64,
) -> Result<()> {
    let [clipboard, shelf, library] = scope.since;
    let tx = rusqlite::Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    if !matches_request(&tx, scope, item)? {
        return Ok(());
    }
    let category = answer.filter(|d| d.confidence >= cutoff).map(|d| &d.choice);
    let suggestion = answer.filter(|d| d.confidence < cutoff).map(|d| &d.choice);
    // A failed or low-confidence recategorization consumes the request and keeps the old result.
    tx.execute(&format!("UPDATE item SET
        category = COALESCE(?7,category), categorySource = CASE WHEN ?7 IS NULL THEN categorySource ELSE 'jev' END,
        categoryConfidence = CASE WHEN ?7 IS NULL AND category IS NOT NULL THEN categoryConfidence ELSE ?8 END,
        categoryModel = CASE WHEN ?7 IS NULL AND category IS NOT NULL THEN categoryModel ELSE ?9 END,
        categorySuggestion = CASE WHEN ?7 IS NULL AND category IS NOT NULL THEN categorySuggestion ELSE ?10 END,
        classifiedAt = strftime('%Y-%m-%d %H:%M:%f','now'), classificationRequest = NULL, classificationForcesRequest = 0
        WHERE id = ?5 AND classificationRequest IS ?6 AND {ELIGIBLE} AND {PENDING}"),
        params![clipboard,shelf,library,scope.ignored,item.id,item.request,category,answer.map(|d| d.confidence),
            answer.and_then(|d| d.model.as_ref()),suggestion])?;
    tx.commit()
}

pub(super) struct Plan {
    pub ids: Vec<Vec<u8>>,
    pub estimate: usize,
    pub redo: bool,
    pub scope: Scope,
}

fn tokens(text: &str) -> usize {
    let ascii = text.bytes().filter(u8::is_ascii).count();
    ascii.div_ceil(4) + text.chars().count() - ascii
}

pub(super) fn plan(path: &Path, scope: Scope, redo: bool) -> Result<Plan> {
    let db = open(path, false)?;
    let overhead = 100
        + tokens(QUESTION)
        + Catalog::load()
            .automatic()
            .iter()
            .map(|(key, description)| tokens(&format!("{key}{description}")) + 8)
            .sum::<usize>();
    let filter = if redo { "1" } else { NEW };
    let [clipboard, shelf, library] = scope.since;
    let mut query = db.prepare(&format!(
        "SELECT {COLUMNS} FROM item WHERE {ELIGIBLE} AND {filter}"
    ))?;
    let mut ids = Vec::new();
    let mut estimate = 0;
    for row in query.query_map(
        params![
            clipboard,
            shelf,
            library,
            scope.ignored,
            scope.length as i64
        ],
        Item::read,
    )? {
        let item = row?;
        estimate += overhead + tokens(&item.state.to_string());
        if item.extracting {
            estimate += scope.length;
        }
        ids.push(item.id);
    }
    Ok(Plan {
        ids,
        estimate,
        redo,
        scope,
    })
}

pub(super) fn enqueue(path: &Path, plan: &Plan) -> Result<usize> {
    let mut db = open(path, true)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !plan.scope.current() {
        return Ok(0);
    }
    let [clipboard, shelf, library] = plan.scope.since;
    let filter = if plan.redo { "1" } else { NEW };
    let mut update = tx.prepare(&format!(
        "UPDATE item SET classificationRequest=?6, classificationForcesRequest=?7
        WHERE id=?5 AND {ELIGIBLE} AND {filter}"
    ))?;
    let token = uuid::Uuid::new_v4().to_string();
    let mut count = 0;
    for id in &plan.ids {
        count += update.execute(params![
            clipboard,
            shelf,
            library,
            plan.scope.ignored,
            id,
            token,
            plan.redo
        ])?;
    }
    drop(update);
    tx.commit()?;
    Ok(count)
}

pub(super) fn cancel(db: &Connection, zone: Option<&str>) -> Result<()> {
    db.execute(
        "UPDATE item SET classificationRequest=NULL, classificationForcesRequest=0
        WHERE classificationRequest IS NOT NULL AND (?1 IS NULL OR zone=?1)",
        [zone],
    )?;
    Ok(())
}

pub(super) fn count(path: &Path, key: Option<&str>) -> Result<usize> {
    open(path, false)?.query_row(
        "SELECT COUNT(*) FROM item WHERE
        (?1 IS NULL AND categorySource='jev') OR (category=?1 AND deletedAt IS NULL)",
        [key],
        |row| Ok(row.get::<_, i64>(0)? as usize),
    )
}

pub(super) fn clear(path: &Path, key: Option<&str>) -> Result<()> {
    let mut db = open(path, true)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if key.is_none() {
        cancel(&tx, None)?;
    }
    tx.execute("UPDATE item SET category=NULL, categorySource=NULL, categoryConfidence=NULL,
        categoryModel=NULL, categorySuggestion=NULL, classifiedAt=strftime('%Y-%m-%d %H:%M:%f','now'),
        classificationRequest=NULL, classificationForcesRequest=0
        WHERE (?1 IS NULL AND categorySource='jev') OR category=?1", [key])?;
    tx.commit()
}

pub(super) fn record_usage(path: &Path, tokens: Option<u64>) {
    if let Ok(db) = open(path, true) {
        let _ = db.execute("INSERT INTO classificationUsage(month,provider,requests,inputTokens,unreportedRequests)
            VALUES (strftime('%Y-%m','now','localtime'),'typeSafe',1,?1,?2)
            ON CONFLICT(month,provider) DO UPDATE SET requests=requests+1,
            inputTokens=inputTokens+excluded.inputTokens, unreportedRequests=unreportedRequests+excluded.unreportedRequests",
            params![tokens.unwrap_or(0).min(i64::MAX as u64) as i64,tokens.is_none()]);
    }
}

pub(super) fn usage(path: &Path) -> Result<(i64, i64, i64)> {
    open(path, false)?
        .query_row(
            "SELECT requests,inputTokens,unreportedRequests FROM classificationUsage
        WHERE month=strftime('%Y-%m','now','localtime') AND provider='typeSafe'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map(Option::unwrap_or_default)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wdrop_persistence::DatabaseWriter;

    #[test]
    fn consent_scope_and_late_responses_protect_existing_items() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trial.sqlite");
        let writer = DatabaseWriter::open(&path).unwrap();
        let id = writer.add_text("A long enough library note", None).unwrap();
        let db = open(&path, true).unwrap();
        let scope = Scope {
            since: [None, Some(1.), Some(1.)],
            ignored: r#"["ignore.me"]"#.to_owned(),
            length: 8,
            epoch: 0,
        };
        for change in [
            "zone='clipboard'",
            "sourceApp='ignore.me'",
            "categorySource='manual'",
            "isSensitive=1",
            "isStack=1",
            "kind='image'",
            "deletedAt='2026-01-01'",
            "addedAt='1970-01-01 00:00:00.000'",
            "blobHash='pending'",
        ] {
            db.execute_batch("SAVEPOINT sample").unwrap();
            db.execute(&format!("UPDATE item SET {change} WHERE rowID=?"), [id])
                .unwrap();
            assert!(next(&db, &scope).unwrap().is_none(), "{change}");
            db.execute_batch("ROLLBACK TO sample; RELEASE sample")
                .unwrap();
        }
        db.execute("UPDATE item SET storage='reference',kind='pdf',title='note.pdf',searchText='/private/note.pdf'||char(10)||'excerpt input',extractedAt=createdAt,classificationRequest='old'",[]).unwrap();
        let item = next(&db, &scope).unwrap().unwrap();
        assert_eq!(item.state["text_excerpt"], "excerpt ");
        assert!(!item.state.to_string().contains("/private"));
        let decision = Decision {
            choice: "report_doc".into(),
            confidence: 0.9,
            model: None,
            tokens: None,
        };
        db.execute(
            "UPDATE item SET searchText='replacement.pdf'||char(10)||'edited body'",
            [],
        )
        .unwrap();
        save(&db, &scope, &item, Some(&decision), 0.6).unwrap();
        assert_eq!(
            count(&path, None).unwrap(),
            0,
            "an edited excerpt invalidates the response"
        );
        let item = next(&db, &scope).unwrap().unwrap();
        db.execute("UPDATE item SET classificationRequest='new'", [])
            .unwrap();
        save(&db, &scope, &item, Some(&decision), 0.6).unwrap();
        assert_eq!(count(&path, None).unwrap(), 0);
        let item = next(&db, &scope).unwrap().unwrap();
        save(&db, &scope, &item, Some(&decision), 0.6).unwrap();
        assert_eq!(count(&path, None).unwrap(), 1);
        db.execute("UPDATE item SET classificationRequest='redo'", [])
            .unwrap();
        let item = next(&db, &scope).unwrap().unwrap();
        save(&db, &scope, &item, None, 0.6).unwrap();
        assert_eq!(count(&path, Some("report_doc")).unwrap(), 1);
        clear(&path, None).unwrap();
        assert!(next(&db, &scope).unwrap().is_none());
        assert_eq!(samples(&db, &scope, false).unwrap().len(), 1);
    }
}
