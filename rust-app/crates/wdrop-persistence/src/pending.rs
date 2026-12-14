use crate::{
    AppPaths, DatabaseWriter, PersistenceError, Representation,
    representations::Entry,
    retention::ClipboardCutoffs,
    writer::{CREATED_AT_SECONDS, Capture},
};
use chrono::{DateTime, Utc};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
};
use uuid::Uuid;
use wdrop_domain::{RegisteredPreferenceDefaults, StorageMode, Zone};

mod store;
mod swift;
use store::PendingClipboardStore;

#[derive(Debug, Eq, PartialEq)]
pub struct PendingClipboardCapture {
    pub capture_id: Uuid,
    pub captured_at: DateTime<Utc>,
    pub formats: Vec<Representation>,
    pub file_paths: Vec<PathBuf>,
    pub source_app: Option<String>,
    pub source_app_name: Option<String>,
}

impl PendingClipboardCapture {
    fn validate(&self) -> Result<(), PersistenceError> {
        if self.formats.is_empty() == self.file_paths.is_empty()
            || self.file_paths.iter().any(|path| !path.is_absolute())
        {
            return Err(PersistenceError::InvalidPendingCapture(
                "expected either Clipboard formats or absolute file paths".into(),
            ));
        }
        Ok(())
    }

    fn sensitive(&self) -> bool {
        Entry::new(&self.formats).is_some_and(|entry| entry.sensitive)
    }
}

// Settings opens its own writer. It must also be able to discard the one copy
// that failed to reach disk. Only the live recorder retains that copy.
type Ingress = Mutex<Option<PendingClipboardCapture>>;
static SLOTS: Mutex<BTreeMap<PathBuf, Weak<Ingress>>> = Mutex::new(BTreeMap::new());

#[derive(Clone)]
pub struct ClipboardQueue {
    paths: AppPaths,
    ingress: Arc<Ingress>,
}

impl ClipboardQueue {
    pub fn new(paths: AppPaths) -> Self {
        let mut slots = SLOTS.lock().unwrap();
        slots.retain(|_, slot| slot.strong_count() > 0);
        let slot = slots.entry(paths.root.clone()).or_default();
        let ingress = slot.upgrade().unwrap_or_else(|| {
            let ingress = Arc::new(Mutex::new(None));
            *slot = Arc::downgrade(&ingress);
            ingress
        });
        Self { paths, ingress }
    }

    /// Register before dispatching a background write so a concurrent clear can see it.
    pub fn enqueue(&self, capture: PendingClipboardCapture) -> Result<(), PersistenceError> {
        capture.validate()?;
        let mut slot = self.ingress.lock().unwrap();
        if slot.is_some() {
            return Err(PersistenceError::InvalidPendingCapture(
                "a capture still awaits disk storage".into(),
            ));
        }
        *slot = Some(capture);
        Ok(())
    }

    /// Run on a worker. Hold the directory lock through staging, replay and acknowledgement.
    pub fn flush(
        &self,
        policy: &RegisteredPreferenceDefaults,
        now: DateTime<Utc>,
    ) -> Result<(), PersistenceError> {
        let store = PendingClipboardStore::lock(&self.paths.root)?;
        let cutoffs = ClipboardCutoffs::new(policy, now);
        let mut records = store.records()?;
        {
            let mut slot = self.ingress.lock().unwrap();
            if let Some(capture) = slot.as_ref() {
                let order = records.last().map_or(0, |r| r.order.saturating_add(1));
                if !cutoffs.expired(capture.captured_at, capture.sensitive())
                    && let Some(record) = store.persist(capture, order)?
                    && !records.iter().any(|r| r.id == record.id)
                {
                    records.push(record);
                }
                *slot = None;
            }
        }
        // A blocked head must not keep later sensitive captures alive.
        store.prune(&mut records, &cutoffs)?;
        let db = DatabaseWriter::open(&self.paths.database())?;
        for record in records {
            // A previous process may have committed and only partly cleaned up its
            // files. The receipt is sufficient even if the target has since moved.
            let committed = db.connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM clipboardSaveReceipt WHERE captureID = ?)",
                [record.id.as_bytes()],
                |row| row.get::<_, bool>(0),
            )?;
            if !committed {
                db.save_pending_clipboard_capture(store.read(&record)?)?;
            }
            store.remove(&record)?;
        }
        // Only a complete drain proves that all remaining receipts are orphaned.
        if let Err(error) = db
            .connection
            .execute("DELETE FROM clipboardSaveReceipt", [])
        {
            eprintln!("Clipboard receipt cleanup failed: {error}");
        }
        db.trim_clipboard_history(policy, now)?;
        Ok(())
    }

    pub fn is_empty(&self) -> Result<bool, PersistenceError> {
        let store = PendingClipboardStore::lock(&self.paths.root)?;
        Ok(self.ingress.lock().unwrap().is_none() && store.records()?.is_empty())
    }

    pub fn prune(
        &self,
        policy: &RegisteredPreferenceDefaults,
        now: DateTime<Utc>,
    ) -> Result<(), PersistenceError> {
        let cutoffs = ClipboardCutoffs::new(policy, now);
        self.ingress
            .lock()
            .unwrap()
            .take_if(|c| cutoffs.expired(c.captured_at, c.sensitive()));
        let store = PendingClipboardStore::lock(&self.paths.root)?;
        store.prune(&mut store.records()?, &cutoffs)
    }
}

impl DatabaseWriter {
    fn save_pending_clipboard_capture(
        &self,
        snapshot: store::Snapshot,
    ) -> Result<(), PersistenceError> {
        let capture = snapshot.capture;
        let metadata = Capture {
            id: capture.capture_id,
            at: capture.captured_at,
            source_app: capture.source_app.as_deref(),
            source_app_name: capture.source_app_name.as_deref(),
            pending: true,
        };
        if !capture.file_paths.is_empty() {
            self.store_files(
                &capture.file_paths,
                Zone::Clipboard,
                StorageMode::Reference,
                None,
                metadata,
                &snapshot.files,
            )?;
        } else {
            let entry = match snapshot.swift_content {
                Some(content) => content.entry(&capture.formats)?,
                None => Entry::new(&capture.formats)
                    .ok_or_else(|| store::invalid("unsupported stored Clipboard formats"))?,
            };
            self.store_clipboard(&entry, metadata)?;
        }
        Ok(())
    }

    pub fn clear_clipboard_history(
        &self,
        since: Option<DateTime<Utc>>,
    ) -> Result<usize, PersistenceError> {
        let store = PendingClipboardStore::lock(&self.root)?;
        let queue = ClipboardQueue::new(AppPaths {
            root: self.root.clone(),
        });
        let mut slot = queue.ingress.lock().unwrap();
        let since = since.map(|date| date.timestamp_millis());
        let tx = self.transaction()?;
        let removed = tx.execute(
            &format!(
                "DELETE FROM item WHERE zone='clipboard' AND parentRowID IS NULL
             AND (?1 IS NULL OR {CREATED_AT_SECONDS} >= ?1 / 1000.0)"
            ),
            [since],
        )?;
        tx.execute(
            "DELETE FROM siteIcon WHERE NOT EXISTS (
                SELECT 1 FROM item WHERE kind='link' AND instr(lower(searchText), '://' || siteIcon.host)>0)",
            [],
        )?;
        // Remove pending data before committing the clear. Interrupted cleanup can
        // leave a receipt, but never leave a replayable copy of cleared history.
        if let Some(since) = since {
            for record in store.records()? {
                if record.at.timestamp_millis() >= since {
                    store.remove(&record)?;
                    tx.execute(
                        "DELETE FROM clipboardSaveReceipt WHERE captureID = ?",
                        [record.id.as_bytes()],
                    )?;
                }
            }
        } else {
            store.remove_all()?;
            tx.execute("DELETE FROM clipboardSaveReceipt", [])?;
        }
        tx.commit()?;
        slot.take_if(|capture| {
            since.is_none_or(|date| capture.captured_at.timestamp_millis() >= date)
        });
        Ok(removed)
    }
}

#[cfg(test)]
mod tests;
