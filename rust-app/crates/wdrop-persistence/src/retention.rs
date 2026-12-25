use crate::{
    DatabaseWriter, PersistenceError,
    writer::{CREATED_AT_SECONDS, timestamp},
};
use chrono::{DateTime, TimeDelta, Utc};
use rusqlite::params;
use wdrop_domain::RegisteredPreferenceDefaults;

pub(crate) struct ClipboardCutoffs {
    oldest_ms: Option<i64>,
    sensitive_ms: Option<i64>,
}

impl ClipboardCutoffs {
    pub fn new(policy: &RegisteredPreferenceDefaults, now: DateTime<Utc>) -> Self {
        let cutoff = |duration: Option<TimeDelta>| {
            duration
                .filter(|d| *d > TimeDelta::zero())
                .and_then(|age| now.checked_sub_signed(age))
                .map(|date| date.timestamp_millis())
        };
        Self {
            oldest_ms: cutoff(TimeDelta::try_days(policy.clipboard_retention_days)),
            sensitive_ms: cutoff(TimeDelta::try_hours(
                policy.clipboard_sensitive_retention_hours,
            )),
        }
    }

    pub fn expired(&self, at: DateTime<Utc>, sensitive: bool) -> bool {
        let at = at.timestamp_millis();
        self.oldest_ms.is_some_and(|date| at < date)
            || (sensitive && self.sensitive_ms.is_some_and(|date| at < date))
    }
}

impl DatabaseWriter {
    /// Mirror ClipboardHistory.trimClipboardHistory. Only a top-level clipboard row
    /// can expire independently. SQLite cascades from that row to its stack and formats.
    pub fn trim_clipboard_history(
        &self,
        policy: &RegisteredPreferenceDefaults,
        now: DateTime<Utc>,
    ) -> Result<usize, PersistenceError> {
        let cutoff = ClipboardCutoffs::new(policy, now);
        let undo = now.checked_sub_signed(TimeDelta::hours(1)).map(timestamp);
        let limit = policy.clipboard_maximum_item_count.max(1);
        let bytes = policy
            .clipboard_maximum_total_size_mb
            .max(1)
            .saturating_mul(1_048_576);
        let tx = self.transaction()?;
        crate::lan::trimming(&tx, true)?;
        let mut removed = tx.execute(
            &format!(
                "DELETE FROM item WHERE zone='clipboard' AND parentRowID IS NULL
             AND (deletedAt < ?1 OR (deletedAt IS NULL AND ({CREATED_AT_SECONDS} < ?2 / 1000.0
                 OR (isSensitive AND {CREATED_AT_SECONDS} < ?3 / 1000.0))))"
            ),
            params![undo, cutoff.oldest_ms, cutoff.sensitive_ms],
        )?;
        removed += tx.execute(
            &format!("DELETE FROM item WHERE rowID IN (
                SELECT rowID FROM item WHERE zone='clipboard' AND deletedAt IS NULL AND parentRowID IS NULL
                ORDER BY {CREATED_AT_SECONDS} DESC, rowID DESC LIMIT -1 OFFSET ?)"), [limit],
        )?;
        let total: i64 = tx.query_row(
            "SELECT coalesce(sum(r.totalBytes),0) FROM item i JOIN itemRepSize r ON i.rowID=r.itemRowID
             WHERE i.zone='clipboard' AND i.deletedAt IS NULL AND i.parentRowID IS NULL", [], |row|row.get(0),
        )?;
        if total > bytes {
            // Remove just enough rows, starting with the oldest images and files.
            removed += tx.execute(
                &format!("DELETE FROM item WHERE rowID IN (
                  SELECT id FROM (
                    SELECT i.rowID AS id, sum(r.totalBytes) OVER (
                      ORDER BY (i.kind='image' OR i.storage!='copy' OR i.blobHash IS NOT NULL OR i.isStack) DESC,
                               {CREATED_AT_SECONDS}, i.rowID ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING
                    ) AS freed
                    FROM item i JOIN itemRepSize r ON r.itemRowID=i.rowID
                    WHERE i.zone='clipboard' AND i.deletedAt IS NULL AND i.parentRowID IS NULL AND r.totalBytes>0
                  ) WHERE coalesce(freed,0) < ?)"), [total-bytes],
            )?;
        }
        if removed != 0 {
            tx.execute("DELETE FROM siteIcon WHERE NOT EXISTS (
                SELECT 1 FROM item WHERE kind='link' AND instr(lower(searchText), '://' || siteIcon.host)>0)", [])?;
        }
        crate::lan::trimming(&tx, false)?;
        tx.commit()?;
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DatabaseReader, Representation};

    #[test]
    fn expires_by_age_and_sensitivity_without_crossing_zone_or_undo_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&path).unwrap();
        let now = Utc::now();
        let save = |text: &str, hours: i64| {
            let id = writer
                .save_clipboard_text(text, None, None)
                .unwrap()
                .unwrap();
            writer
                .connection
                .execute(
                    "UPDATE item SET createdAt=? WHERE rowID=?",
                    params![timestamp(now - TimeDelta::hours(hours)), id],
                )
                .unwrap();
            id
        };
        let expired = save("https://expired.example", 721);
        let boundary = save("exactly 30 days", 720);
        let secret = save("4111 1111 1111 1111", 25);
        let current_secret = save("4111111111111111", 24);
        let pinned = save("pinned", 800);
        writer.pin(&[pinned]).unwrap();
        writer
            .connection
            .execute(
                "UPDATE item SET createdAt='2000-01-01 00:00:00.000' WHERE rowID=?",
                [pinned],
            )
            .unwrap();
        let undo = save("undoable", 800);
        let purged = save("past undo", 20);
        writer.mark_deleted(&[undo, purged]).unwrap();
        writer
            .connection
            .execute(
                "UPDATE item SET deletedAt=? WHERE rowID=?",
                params![timestamp(now - TimeDelta::hours(2)), purged],
            )
            .unwrap();
        writer
            .connection
            .execute(
                "INSERT INTO siteIcon VALUES('expired.example', x'ff', ?)",
                [timestamp(now)],
            )
            .unwrap();
        let policy = RegisteredPreferenceDefaults::default();
        assert_eq!(writer.trim_clipboard_history(&policy, now).unwrap(), 3);
        let reader = DatabaseReader::open(&path).unwrap();
        for id in [expired, secret, purged] {
            assert_eq!(reader.search_text(id).unwrap(), None);
            assert!(reader.representations(id).unwrap().is_empty());
        }
        for id in [boundary, current_secret, pinned, undo] {
            assert!(reader.search_text(id).unwrap().is_some());
        }
        assert_eq!(
            reader
                .connection
                .query_row("SELECT count(*) FROM siteIcon", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
        let permanent = RegisteredPreferenceDefaults {
            clipboard_retention_days: 0,
            clipboard_sensitive_retention_hours: 0,
            ..policy
        };
        writer.restore(&[undo]).unwrap();
        assert_eq!(
            writer
                .trim_clipboard_history(&permanent, now + TimeDelta::days(90))
                .unwrap(),
            0
        );
    }

    #[test]
    fn size_evicts_images_first_and_count_keeps_whole_stacks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&path).unwrap();
        let text = writer
            .save_clipboard_text("keep older text", None, None)
            .unwrap()
            .unwrap();
        let image = |byte| {
            writer
                .save_clipboard(
                    &[Representation {
                        item_index: 0,
                        type_id: "public.png".into(),
                        data: vec![byte; 600_000],
                    }],
                    None,
                    None,
                )
                .unwrap()
                .unwrap()
        };
        let older = image(1);
        let newer = image(2);
        let now = Utc::now();
        let policy = RegisteredPreferenceDefaults {
            clipboard_maximum_total_size_mb: 1,
            ..Default::default()
        };
        assert_eq!(writer.trim_clipboard_history(&policy, now).unwrap(), 1);
        let reader = DatabaseReader::open(&path).unwrap();
        assert!(reader.representations(older).unwrap().is_empty());
        assert_eq!(
            reader
                .recent_items("clipboard", 10)
                .unwrap()
                .iter()
                .map(|r| r.row_id)
                .collect::<Vec<_>>(),
            [newer, text]
        );
        let sources = tempfile::tempdir().unwrap();
        let files = ["A", "B"].map(|name| sources.path().join(name));
        for file in &files {
            std::fs::write(file, b"file").unwrap();
        }
        let stack = writer.save_clipboard_files(&files, None, None).unwrap();
        let policy = RegisteredPreferenceDefaults {
            clipboard_maximum_item_count: 1,
            ..policy
        };
        assert_eq!(writer.trim_clipboard_history(&policy, now).unwrap(), 2);
        assert_eq!(reader.stack_members(stack).unwrap().len(), 2);
        writer.save_clipboard_text("newest", None, None).unwrap();
        assert_eq!(writer.trim_clipboard_history(&policy, now).unwrap(), 1);
        assert_eq!(
            reader
                .connection
                .query_row("SELECT count(*) FROM item", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            1
        );
        for file in &files {
            assert_eq!(std::fs::read(file).unwrap(), b"file");
        }
    }
}
