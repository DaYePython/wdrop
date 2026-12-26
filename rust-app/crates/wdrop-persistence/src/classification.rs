use crate::PersistenceError;
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Result as SqlResult, Row, TransactionBehavior, params,
};
use serde_json::{Value, json};
use std::{
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
};
use uuid::Uuid;
use wdrop_domain::{
    ClassificationDecision, ClassificationPlan, ClassificationScope, ClassificationUsage,
};

pub struct ClassificationStore {
    connection: Connection,
    root: Option<PathBuf>,
}

impl Deref for ClassificationStore {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        &self.connection
    }
}

impl DerefMut for ClassificationStore {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.connection
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClassificationCandidate {
    pub id: Vec<u8>,
    pub request: Option<String>,
    pub state: Value,
    pub extracting: bool,
    pub content: Option<String>,
    pub blob: Option<String>,
    pub forced: bool,
}

const ELIGIBLE: &str = "deletedAt IS NULL AND isStack = 0 AND isSensitive = 0 AND kind != 'image'
    AND classificationRequest IS NOT 'external-opt-out'
    AND NOT (zone = 'clipboard' AND kind IN ('text','richText') AND length(trim(searchText)) < 8)
    AND NOT wdrop_app_excluded(sourceApp, ?4)
    AND CASE zone WHEN 'clipboard' THEN ?1 WHEN 'shelf' THEN ?2 WHEN 'library' THEN ?3 END IS NOT NULL";
const AUTOMATIC: &str = "categorySource IS NOT 'manual'";
const NEW: &str =
    "classifiedAt IS NULL AND categorySource IS NULL AND classificationRequest IS NULL";
const PENDING: &str = "(extractedAt IS NOT NULL OR (blobHash IS NULL AND bookmark IS NULL))
    AND (categorySource IS NOT 'manual' OR classificationForcesRequest = 1)
    AND (classificationRequest IS NOT NULL OR (classifiedAt IS NULL AND categorySource IS NULL
      AND COALESCE(addedAt, createdAt) >= strftime('%Y-%m-%d %H:%M:%f',
      CASE zone WHEN 'clipboard' THEN ?1 WHEN 'shelf' THEN ?2 WHEN 'library' THEN ?3 END, 'unixepoch')))";
const COLUMNS: &str = "id, classificationRequest, title, kind, byteSize, sourceAppName,
    wdrop_classification_excerpt(searchText, storage != 'copy' OR blobHash IS NOT NULL, ?5),
    (storage != 'copy' OR blobHash IS NOT NULL) AND extractedAt IS NULL,
    contentHash, blobHash, classificationForcesRequest,
    sourceURL, (storage != 'copy' OR blobHash IS NOT NULL), lastKnownPath";

impl ClassificationStore {
    pub fn open(path: &Path) -> Result<Self, PersistenceError> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        crate::reader::register_query_functions(&connection)?;
        Ok(Self {
            connection,
            root: path.parent().map(Path::to_owned),
        })
    }

    pub fn open_read_only(path: &Path) -> Result<Self, PersistenceError> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        crate::reader::register_query_functions(&connection)?;
        Ok(Self {
            connection,
            root: path.parent().map(Path::to_owned),
        })
    }

    fn read_candidate_with_root(
        root: Option<&Path>,
        row: &Row<'_>,
    ) -> SqlResult<ClassificationCandidate> {
        let mut title: String = row.get(2)?;
        let kind: String = row.get(3)?;
        let mut excerpt: Option<String> = row.get(6)?;
        if kind == "link" {
            for text in std::iter::once(&mut title).chain(excerpt.iter_mut()) {
                if let Some(index) = text.find(['?', '#']) {
                    text.truncate(index);
                }
            }
        }
        let blob: Option<String> = row.get(9)?;
        let source_url: Option<String> = row.get(11)?;
        let is_file: bool = row.get(12)?;
        let last_known_path: Option<String> = row.get(13)?;

        let mut state = json!({"name": title, "kind": kind});
        if is_file {
            if let Some(uti) = file_uti_for_name(&title) {
                state["uti"] = json!(uti);
            }
            if kind == "pdf"
                && let Some(root) = root
            {
                let path = match blob.as_deref() {
                    Some(hash) => crate::content::blob_path(root, hash).ok(),
                    None => last_known_path.map(PathBuf::from),
                };
                if let Some(pages) = path.as_deref().and_then(crate::extraction::pdf_page_count) {
                    state["page_count"] = json!(pages);
                }
            }
        }
        if let Some(size) = row.get::<_, Option<i64>>(4)? {
            state["size_bytes"] = json!(size);
        }
        if let Some(app) = row.get::<_, Option<String>>(5)? {
            state["source_app"] = json!(app);
        }
        if let Some(mut url) = source_url.filter(|u| !u.is_empty()) {
            if let Some(index) = url.find(['?', '#']) {
                url.truncate(index);
            }
            if !url.is_empty() {
                state["source_url"] = json!(url);
            }
        }
        if let Some(text) = excerpt.filter(|text| !text.is_empty()) {
            state["text_excerpt"] = json!(text);
        }
        Ok(ClassificationCandidate {
            id: row.get(0)?,
            request: row.get(1)?,
            state,
            extracting: row.get(7)?,
            content: row.get(8)?,
            blob,
            forced: row.get(10)?,
        })
    }

    pub fn next(
        &self,
        scope: &ClassificationScope,
    ) -> Result<Option<ClassificationCandidate>, PersistenceError> {
        Ok(self.next_batch(scope, 1)?.into_iter().next())
    }

    pub fn next_batch(
        &self,
        scope: &ClassificationScope,
        limit: usize,
    ) -> Result<Vec<ClassificationCandidate>, PersistenceError> {
        let [clipboard, shelf, library] = scope.since;
        let root = self.root.as_deref();
        let mut stmt = self.connection.prepare(&format!(
            "SELECT {COLUMNS} FROM item WHERE {ELIGIBLE} AND {PENDING}
             ORDER BY createdAt DESC, rowID DESC LIMIT ?6"
        ))?;
        let rows = stmt.query_map(
            params![
                clipboard,
                shelf,
                library,
                ignored_apps_json(&scope.ignored_apps),
                scope.excerpt_length as i64,
                limit.max(1) as i64
            ],
            |row| Self::read_candidate_with_root(root, row),
        )?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn samples(
        &self,
        scope: &ClassificationScope,
        overlap: bool,
    ) -> Result<Vec<ClassificationCandidate>, PersistenceError> {
        let [clipboard, shelf, library] = scope.since;
        let condition = if overlap {
            "categorySource='jev' AND category != 'other'"
        } else {
            "classifiedAt IS NOT NULL AND (category IS NULL OR category='other')"
        };
        let mut query = self.connection.prepare(&format!(
            "SELECT {COLUMNS} FROM item WHERE {ELIGIBLE} AND {AUTOMATIC} AND {condition}
             ORDER BY createdAt DESC, rowID DESC LIMIT ?6"
        ))?;
        let rows = query.query_map(
            params![
                clipboard,
                shelf,
                library,
                ignored_apps_json(&scope.ignored_apps),
                scope.excerpt_length as i64,
                if overlap { 20 } else { 60 }
            ],
            |row| Self::read_candidate_with_root(None, row),
        )?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn reuse_if_current(
        &self,
        scope: &ClassificationScope,
        item: &ClassificationCandidate,
        current: impl FnOnce() -> bool,
    ) -> Result<bool, PersistenceError> {
        if item.forced || (item.content.is_none() && item.blob.is_none()) {
            return Ok(false);
        }
        let tx = self.connection.unchecked_transaction()?;
        let previous: Option<(String, Option<f64>, Option<String>)> = tx
            .query_row(
                "SELECT category, categoryConfidence, categoryModel FROM item
             WHERE categorySource='jev' AND category IS NOT NULL AND id != ?1
               AND (contentHash IN (?2,?3) OR blobHash IN (?2,?3))
             ORDER BY classifiedAt DESC, rowID DESC LIMIT 1",
                params![item.id, item.content, item.blob],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((category, confidence, model)) = previous else {
            return Ok(false);
        };
        if !self.matches_request(scope, item)? || !current() {
            return Ok(false);
        }
        let changed = tx.execute(
            "UPDATE item SET category=?2, categorySource='jev', categoryConfidence=?3,
             categoryModel=?4, categorySuggestion=NULL, classifiedAt=strftime('%Y-%m-%d %H:%M:%f','now'),
             classificationRequest=NULL, classificationForcesRequest=0 WHERE id=?1",
            params![item.id, category, confidence, model],
        )?;
        tx.commit()?;
        Ok(changed == 1)
    }

    pub fn matches_request(
        &self,
        scope: &ClassificationScope,
        item: &ClassificationCandidate,
    ) -> Result<bool, PersistenceError> {
        let [clipboard, shelf, library] = scope.since;
        let root = self.root.as_deref();
        let current = self
            .connection
            .query_row(
                &format!("SELECT {COLUMNS} FROM item WHERE id=?6 AND {ELIGIBLE} AND {PENDING}"),
                params![
                    clipboard,
                    shelf,
                    library,
                    ignored_apps_json(&scope.ignored_apps),
                    scope.excerpt_length as i64,
                    item.id
                ],
                |row| Self::read_candidate_with_root(root, row),
            )
            .optional()?;
        Ok(current.as_ref() == Some(item))
    }

    pub fn save(
        &self,
        scope: &ClassificationScope,
        item: &ClassificationCandidate,
        answer: Option<&ClassificationDecision>,
        cutoff: f64,
    ) -> Result<(), PersistenceError> {
        self.save_if_current(scope, item, answer, cutoff, || true)?;
        Ok(())
    }

    pub fn save_if_current(
        &self,
        scope: &ClassificationScope,
        item: &ClassificationCandidate,
        answer: Option<&ClassificationDecision>,
        cutoff: f64,
        current: impl FnOnce() -> bool,
    ) -> Result<bool, PersistenceError> {
        let tx =
            rusqlite::Transaction::new_unchecked(&self.connection, TransactionBehavior::Immediate)?;
        if !self.matches_request(scope, item)? || !current() {
            return Ok(false);
        }
        let category = answer
            .filter(|decision| decision.confidence >= cutoff)
            .map(|decision| &decision.choice);
        if item.request.is_some() && category.is_none() {
            let kept = tx.execute(
                "UPDATE item SET classificationRequest=NULL, classificationForcesRequest=0,
                    classifiedAt=strftime('%Y-%m-%d %H:%M:%f','now')
                 WHERE id=?1 AND (?2 OR category IS NOT NULL OR categorySource='manual')",
                params![item.id, answer.is_none()],
            )?;
            if kept > 0 {
                tx.commit()?;
                return Ok(true);
            }
        }
        let suggestion = answer
            .filter(|_| category.is_none())
            .map(|decision| &decision.choice);
        let changed = tx.execute(
            "UPDATE item SET category=?2, categorySource=CASE WHEN ?2 IS NOT NULL THEN 'jev' END,
                categoryConfidence=?3, categoryModel=?4, categorySuggestion=?5,
                classifiedAt=strftime('%Y-%m-%d %H:%M:%f','now'),
                classificationRequest=NULL, classificationForcesRequest=0 WHERE id=?1",
            params![
                item.id,
                category,
                answer.map(|decision| decision.confidence),
                answer.and_then(|decision| decision.model.as_ref()),
                suggestion
            ],
        )?;
        tx.commit()?;
        Ok(changed != 0)
    }

    pub fn cancel(&self, zone: Option<&str>) -> Result<(), PersistenceError> {
        self.connection.execute(
            "UPDATE item SET classificationRequest=NULL, classificationForcesRequest=0
             WHERE classificationRequest IS NOT NULL
               AND classificationRequest IS NOT 'external-opt-out'
               AND (?1 IS NULL OR zone=?1)",
            [zone],
        )?;
        Ok(())
    }

    pub fn count(&self, key: Option<&str>) -> Result<usize, PersistenceError> {
        let count: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM item WHERE
                (?1 IS NULL AND categorySource='jev') OR (category=?1 AND deletedAt IS NULL)",
            [key],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    pub fn clear(&mut self, key: Option<&str>) -> Result<(), PersistenceError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(category_key) = key {
            tx.execute(
                "UPDATE item SET category=NULL, categorySource=NULL, categoryConfidence=NULL,
                    categoryModel=NULL, classifiedAt=strftime('%Y-%m-%d %H:%M:%f','now')
                 WHERE category=?1",
                [category_key],
            )?;
        } else {
            tx.execute(
                "UPDATE item SET classificationRequest=NULL, classificationForcesRequest=0
                 WHERE classificationRequest IS NOT NULL
                   AND classificationRequest IS NOT 'external-opt-out'",
                [],
            )?;
            tx.execute(
                "UPDATE item SET category=NULL, categorySource=NULL, categoryConfidence=NULL,
                    categoryModel=NULL, categorySuggestion=NULL
                 WHERE categorySource='jev'",
                [],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn record_usage(&self, tokens: Option<u64>) {
        let _ = self.connection.execute(
            "INSERT INTO classificationUsage(month,provider,requests,inputTokens,unreportedRequests)
             VALUES (strftime('%Y-%m','now','localtime'),'typeSafe',1,?1,?2)
             ON CONFLICT(month,provider) DO UPDATE SET requests=requests+1,
                inputTokens=inputTokens+excluded.inputTokens,
                unreportedRequests=unreportedRequests+excluded.unreportedRequests",
            params![
                tokens.unwrap_or(0).min(i64::MAX as u64) as i64,
                tokens.is_none()
            ],
        );
    }

    pub fn usage(&self) -> Result<ClassificationUsage, PersistenceError> {
        Ok(self
            .connection
            .query_row(
                "SELECT requests,inputTokens,unreportedRequests FROM classificationUsage
                 WHERE month=strftime('%Y-%m','now','localtime') AND provider='typeSafe'",
                [],
                |row| {
                    Ok(ClassificationUsage {
                        requests: row.get(0)?,
                        input_tokens: row.get(1)?,
                        unreported_requests: row.get(2)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    pub fn plan(
        path: &Path,
        scope: ClassificationScope,
        redo: bool,
        overhead: usize,
    ) -> Result<ClassificationPlan, PersistenceError> {
        let store = Self::open_read_only(path)?;
        let filter = if redo { AUTOMATIC } else { NEW };
        let [clipboard, shelf, library] = scope.since;
        let mut query = store.connection.prepare(&format!(
            "SELECT {COLUMNS} FROM item WHERE {ELIGIBLE} AND {filter}"
        ))?;
        let mut ids = Vec::new();
        let mut estimate = 0;
        let excerpt_length = scope.excerpt_length.min(4_000);
        let rows = query.query_map(
            params![
                clipboard,
                shelf,
                library,
                ignored_apps_json(&scope.ignored_apps),
                excerpt_length as i64
            ],
            |row| Self::read_candidate_with_root(None, row),
        )?;
        for row in rows {
            let item = row?;
            estimate += overhead + tokens(&item.state.to_string());
            if item.extracting {
                estimate += excerpt_length;
            }
            ids.push(item.id);
        }
        Ok(ClassificationPlan {
            ids,
            estimate,
            redo,
            scope,
        })
    }

    pub fn enqueue(
        &mut self,
        plan: &ClassificationPlan,
        scope_current: impl FnOnce() -> bool,
    ) -> Result<usize, PersistenceError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !scope_current() {
            return Ok(0);
        }
        let [clipboard, shelf, library] = plan.scope.since;
        let filter = if plan.redo { AUTOMATIC } else { NEW };
        let mut update = tx.prepare(&format!(
            "UPDATE item SET classificationRequest=?6, classificationForcesRequest=?7
             WHERE id=?5 AND {ELIGIBLE} AND {filter}"
        ))?;
        let token = Uuid::new_v4().to_string();
        let ignored = ignored_apps_json(&plan.scope.ignored_apps);
        let mut count = 0;
        for id in &plan.ids {
            count += update.execute(params![
                clipboard, shelf, library, ignored, id, token, plan.redo
            ])?;
        }
        drop(update);
        tx.commit()?;
        Ok(count)
    }

    pub fn selection_candidates(
        &self,
        ids: &[Uuid],
        scope: &ClassificationScope,
    ) -> Result<Vec<(Uuid, bool)>, PersistenceError> {
        let [clipboard, shelf, library] = scope.since;
        let ignored = ignored_apps_json(&scope.ignored_apps);
        let mut query = self.connection.prepare(&format!(
            "SELECT id, categorySource IS 'manual' FROM item
             WHERE (id=?5 OR parentRowID IN (
                SELECT rowID FROM item WHERE id=?5 AND isStack=1 AND deletedAt IS NULL
             )) AND {ELIGIBLE}"
        ))?;
        let mut candidates = std::collections::BTreeMap::new();
        for id in ids {
            let rows = query.query_map(
                params![clipboard, shelf, library, ignored, id.as_bytes()],
                |row| Ok((Uuid::from_bytes(row.get(0)?), row.get::<_, bool>(1)?)),
            )?;
            for row in rows {
                let (id, manual) = row?;
                candidates.insert(id, manual);
            }
        }
        Ok(candidates.into_iter().collect())
    }

    pub fn enqueue_selection(
        &mut self,
        ids: &[Uuid],
        scope: &ClassificationScope,
        include_manual: bool,
    ) -> Result<usize, PersistenceError> {
        self.enqueue_selection_if_current(ids, scope, include_manual, || true)
    }

    pub fn enqueue_selection_if_current(
        &mut self,
        ids: &[Uuid],
        scope: &ClassificationScope,
        include_manual: bool,
        scope_current: impl FnOnce() -> bool,
    ) -> Result<usize, PersistenceError> {
        if ids.is_empty() {
            return Ok(0);
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !scope_current() {
            return Ok(0);
        }
        let [clipboard, shelf, library] = scope.since;
        let ignored = ignored_apps_json(&scope.ignored_apps);
        let token = Uuid::new_v4().to_string();
        let mut update = tx.prepare(&format!(
            "UPDATE item SET classificationRequest=?6, classificationForcesRequest=1
             WHERE (id=?5 OR parentRowID IN (
                SELECT rowID FROM item WHERE id=?5 AND isStack=1 AND deletedAt IS NULL
             )) AND {ELIGIBLE} AND (?7 OR {AUTOMATIC}) AND classificationRequest IS NOT ?6"
        ))?;
        let mut count = 0;
        for id in ids {
            count += update.execute(params![
                clipboard,
                shelf,
                library,
                ignored,
                id.as_bytes(),
                token,
                include_manual
            ])?;
        }
        drop(update);
        tx.commit()?;
        Ok(count)
    }
}

pub fn file_uti_for_name(name: &str) -> Option<&'static str> {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())?
        .to_ascii_lowercase();
    Some(match ext.as_str() {
        "pdf" => "com.adobe.pdf",
        "txt" | "log" => "public.plain-text",
        "md" | "markdown" => "net.daringfireball.markdown",
        "rtf" => "public.rtf",
        "rtfd" => "com.apple.rtfd",
        "html" | "htm" => "public.html",
        "json" => "public.json",
        "xml" => "public.xml",
        "yaml" | "yml" => "public.yaml",
        "csv" => "public.comma-separated-values-text",
        "tsv" => "public.tab-separated-values-text",
        "doc" => "com.microsoft.word.doc",
        "docx" => "org.openxmlformats.wordprocessingml.document",
        "odt" => "org.oasis-open.opendocument.text",
        "xls" => "com.microsoft.excel.xls",
        "xlsx" => "org.openxmlformats.spreadsheetml.sheet",
        "ppt" => "com.microsoft.powerpoint.ppt",
        "pptx" => "org.openxmlformats.presentationml.presentation",
        "png" => "public.png",
        "jpg" | "jpeg" => "public.jpeg",
        "gif" => "com.compuserve.gif",
        "webp" => "org.webmproject.webp",
        "tiff" | "tif" => "public.tiff",
        "bmp" => "com.microsoft.bmp",
        "heic" => "public.heic",
        "svg" => "public.svg-image",
        "zip" => "public.zip-archive",
        "tar" => "public.tar-archive",
        "gz" | "tgz" => "org.gnu.gnu-zip-archive",
        "7z" => "org.7-zip.7-zip-archive",
        "dmg" => "com.apple.disk-image-udif",
        "exe" | "msi" | "msix" => "com.microsoft.windows-executable",
        "mp4" | "m4v" => "public.mpeg-4",
        "mov" => "com.apple.quicktime-movie",
        "mp3" => "public.mp3",
        "wav" => "com.microsoft.waveform-audio",
        "swift" => "public.swift-source",
        "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "c" | "cpp" | "h" | "hpp" | "go" | "java"
        | "kt" | "rb" | "php" | "sh" | "ps1" | "sql" | "toml" => "public.source-code",
        _ => return None,
    })
}

fn ignored_apps_json(apps: &[String]) -> String {
    json!(apps).to_string()
}

fn tokens(text: &str) -> usize {
    let ascii = text.bytes().filter(u8::is_ascii).count();
    ascii.div_ceil(4) + text.chars().count() - ascii
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DatabaseWriter;
    use wdrop_domain::{ClassificationDecision, ClassificationScope};

    fn scope() -> ClassificationScope {
        ClassificationScope {
            since: [None, Some(1.), Some(1.)],
            ignored_apps: vec!["ignore.me".into()],
            excerpt_length: 8,
            epoch: 0,
        }
    }

    #[test]
    fn excerpts_keep_graphemes_and_use_the_display_name_for_uti() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("test.sqlite");
        let writer = DatabaseWriter::open(&path).unwrap();
        writer.add_text("1234567👩‍💻内容", None).unwrap();
        let store = ClassificationStore::open(&path).unwrap();
        let item = store.next(&scope()).unwrap().unwrap();
        assert_eq!(item.state["text_excerpt"], "1234567👩‍💻");
        store.execute_batch(
            "UPDATE item SET storage='reference', title='note.md', lastKnownPath='/private/note.txt',
             searchText='/private/note.txt'||char(10)||searchText, extractedAt=createdAt",
        ).unwrap();
        let item = store.next(&scope()).unwrap().unwrap();
        assert_eq!(item.state["text_excerpt"], "1234567👩‍💻");
        assert_eq!(item.state["uti"], "net.daringfireball.markdown");
        assert!(!item.state.to_string().contains("/private"));
    }

    #[test]
    fn manual_selection_keeps_category_until_confident_current_answer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("manual.sqlite");
        let writer = DatabaseWriter::open(&path).unwrap();
        writer.add_text("manual classification", None).unwrap();
        let mut store = ClassificationStore::open(&path).unwrap();
        let scope = scope();
        let item = store.next(&scope).unwrap().unwrap();
        let id = Uuid::from_slice(&item.id).unwrap();
        store
            .execute_batch("UPDATE item SET categorySource='manual', category='report_doc'")
            .unwrap();
        let plan = ClassificationStore::plan(&path, scope.clone(), true, 0).unwrap();
        assert!(plan.ids.is_empty());
        assert_eq!(
            store.selection_candidates(&[id, id], &scope).unwrap(),
            vec![(id, true)]
        );
        assert_eq!(store.enqueue_selection(&[id], &scope, false).unwrap(), 0);
        let stale = store
            .enqueue_selection_if_current(&[id], &scope, true, || false)
            .unwrap();
        assert_eq!(stale, 0);
        let mut decision = ClassificationDecision {
            choice: "invoice_receipt".into(),
            confidence: 0.3,
            model: None,
            tokens: None,
        };
        for answer in [None, Some(&decision)] {
            assert_eq!(store.enqueue_selection(&[id, id], &scope, true).unwrap(), 1);
            let pending = store.next(&scope).unwrap().unwrap();
            assert!(pending.forced);
            assert_eq!(store.count(Some("report_doc")).unwrap(), 1);
            store.save(&scope, &pending, answer, 0.6).unwrap();
            assert!(store.next(&scope).unwrap().is_none());
            assert_eq!(store.count(Some("report_doc")).unwrap(), 1);
        }
        store.enqueue_selection(&[id], &scope, true).unwrap();
        let revoked = store.next(&scope).unwrap().unwrap();
        store.cancel(None).unwrap();
        decision.confidence = 0.9;
        store.save(&scope, &revoked, Some(&decision), 0.6).unwrap();
        assert_eq!(store.count(Some("report_doc")).unwrap(), 1);
        store.enqueue_selection(&[id], &scope, true).unwrap();
        let pending = store.next(&scope).unwrap().unwrap();
        store.save(&scope, &pending, Some(&decision), 0.6).unwrap();
        assert_eq!(store.count(Some("invoice_receipt")).unwrap(), 1);
        assert_eq!(store.count(None).unwrap(), 1);
    }

    #[test]
    fn mixed_selection_can_skip_manual_and_rechecks_eligibility_on_enqueue() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mixed.sqlite");
        let writer = DatabaseWriter::open(&path).unwrap();
        for text in [
            "manual item",
            "automatic item",
            "withdrawn item",
            "ignored item",
        ] {
            writer.add_text(text, None).unwrap();
        }
        let mut store = ClassificationStore::open(&path).unwrap();
        store.execute_batch(
            "UPDATE item SET categorySource='manual', category='report_doc' WHERE searchText='manual item';
             UPDATE item SET sourceApp='ignore.me' WHERE searchText='ignored item';"
        ).unwrap();
        let ids = store
            .prepare("SELECT id FROM item ORDER BY rowID")
            .unwrap()
            .query_map([], |row| Ok(Uuid::from_bytes(row.get(0)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let scope = scope();
        let candidates = store.selection_candidates(&ids, &scope).unwrap();
        assert_eq!(candidates.len(), 3);
        assert!(candidates.contains(&(ids[0], true)));
        assert!(candidates.contains(&(ids[1], false)));
        let selected = candidates.into_iter().map(|(id, _)| id).collect::<Vec<_>>();
        store
            .execute(
                "UPDATE item SET isSensitive=1 WHERE id=?",
                [ids[2].as_bytes()],
            )
            .unwrap();
        assert_eq!(
            store.enqueue_selection(&selected, &scope, false).unwrap(),
            1
        );
        let queued = store
            .query_row(
                "SELECT id FROM item WHERE classificationRequest IS NOT NULL",
                [],
                |row| Ok(Uuid::from_bytes(row.get(0)?)),
            )
            .unwrap();
        assert_eq!(queued, ids[1]);
        assert_eq!(store.count(Some("report_doc")).unwrap(), 1);
    }

    #[test]
    fn ignored_manual_items_and_manual_none_are_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("excluded.sqlite");
        let writer = DatabaseWriter::open(&path).unwrap();
        writer.add_text("excluded manual item", None).unwrap();
        let mut store = ClassificationStore::open(&path).unwrap();
        let scope = scope();
        let item = store.next(&scope).unwrap().unwrap();
        let id = Uuid::from_slice(&item.id).unwrap();
        store
            .execute_batch(
                "UPDATE item SET sourceApp='ignore.me', category='other', categorySource='manual'",
            )
            .unwrap();
        assert_eq!(store.enqueue_selection(&[id], &scope, true).unwrap(), 0);
        assert_eq!(store.count(Some("other")).unwrap(), 1);
        store
            .execute_batch("UPDATE item SET sourceApp=NULL, category=NULL")
            .unwrap();
        store.enqueue_selection(&[id], &scope, true).unwrap();
        let item = store.next(&scope).unwrap().unwrap();
        let decision = ClassificationDecision {
            choice: "report_doc".into(),
            confidence: 0.1,
            model: None,
            tokens: None,
        };
        store.save(&scope, &item, Some(&decision), 0.6).unwrap();
        assert!(store.samples(&scope, false).unwrap().is_empty());
        let preserved: bool = store
            .query_row(
                "SELECT categorySource='manual' AND category IS NULL AND categorySuggestion IS NULL
                 AND classificationRequest IS NULL AND classificationForcesRequest=0 FROM item",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(preserved);
    }

    #[test]
    fn consent_scope_and_late_responses_protect_existing_items() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trial.sqlite");
        let writer = DatabaseWriter::open(&path).unwrap();
        let id = writer.add_text("A long enough library note", None).unwrap();
        let mut store = ClassificationStore::open(&path).unwrap();
        let scope = scope();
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
            store.connection.execute_batch("SAVEPOINT sample").unwrap();
            store
                .connection
                .execute(&format!("UPDATE item SET {change} WHERE rowID=?"), [id])
                .unwrap();
            assert!(store.next(&scope).unwrap().is_none(), "{change}");
            store
                .connection
                .execute_batch("ROLLBACK TO sample; RELEASE sample")
                .unwrap();
        }
        store
            .connection
            .execute(
                "UPDATE item SET storage='reference',kind='pdf',title='note.pdf',
                    searchText='/private/note.pdf'||char(10)||'excerpt input',
                    extractedAt=createdAt,classificationRequest='old'",
                [],
            )
            .unwrap();
        let item = store.next(&scope).unwrap().unwrap();
        assert_eq!(item.state["text_excerpt"], "excerpt ");
        assert!(!item.state.to_string().contains("/private"));
        let decision = ClassificationDecision {
            choice: "report_doc".into(),
            confidence: 0.9,
            model: None,
            tokens: None,
        };
        store
            .connection
            .execute(
                "UPDATE item SET searchText='replacement.pdf'||char(10)||'edited body'",
                [],
            )
            .unwrap();
        store.save(&scope, &item, Some(&decision), 0.6).unwrap();
        assert_eq!(
            store.count(None).unwrap(),
            0,
            "an edited excerpt invalidates the response"
        );
        let item = store.next(&scope).unwrap().unwrap();
        store
            .connection
            .execute("UPDATE item SET classificationRequest='new'", [])
            .unwrap();
        store.save(&scope, &item, Some(&decision), 0.6).unwrap();
        assert_eq!(store.count(None).unwrap(), 0);
        let item = store.next(&scope).unwrap().unwrap();
        store.save(&scope, &item, Some(&decision), 0.6).unwrap();
        assert_eq!(store.count(None).unwrap(), 1);
        store
            .connection
            .execute("UPDATE item SET classificationRequest='redo'", [])
            .unwrap();
        let item = store.next(&scope).unwrap().unwrap();
        store.save(&scope, &item, None, 0.6).unwrap();
        assert_eq!(store.count(Some("report_doc")).unwrap(), 1);
        store.clear(None).unwrap();
        assert!(store.next(&scope).unwrap().is_none());
        assert_eq!(store.samples(&scope, false).unwrap().len(), 1);
    }
}
