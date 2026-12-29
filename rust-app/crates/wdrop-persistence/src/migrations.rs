//! Mirror the published GRDB sequence, including the exact DDL used by its
//! debug schema comparison. SQLite preserves whitespace in sqlite_schema.
use crate::{PersistenceError, lifecycle};
use chrono::Utc;
use rusqlite::{Connection, MAIN_DB, OpenFlags, TransactionBehavior, backup::NO_PROGRESS, params};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use wdrop_domain::sha256_hex;

pub(crate) const LATEST: u32 = 20;

pub(crate) fn current_version(db: &Connection) -> Result<u32, PersistenceError> {
    if !db.table_exists(None, "grdb_migrations")? {
        let objects: i64 = db.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",
            [],
            |row| row.get(0),
        )?;
        return if objects == 0 {
            Ok(0)
        } else {
            Err(PersistenceError::UnrecognizedSchema)
        };
    }
    let mut query = db.prepare("SELECT identifier FROM grdb_migrations ORDER BY rowid")?;
    let mut versions = Vec::new();
    for identifier in query.query_map([], |row| row.get::<_, String>(0))? {
        let identifier = identifier?;
        let version = identifier
            .strip_prefix('v')
            .and_then(|v| v.parse::<u32>().ok())
            .ok_or(PersistenceError::UnrecognizedSchema)?;
        if version > LATEST {
            return Err(PersistenceError::NewerDatabase {
                found: version,
                supported: LATEST,
            });
        }
        if identifier != format!("v{version}") {
            return Err(PersistenceError::UnrecognizedSchema);
        }
        versions.push(version);
    }
    let version = versions.len() as u32;
    if version == 0 || !versions.into_iter().eq(1..=version) {
        return Err(PersistenceError::UnrecognizedSchema);
    }
    Ok(version)
}

pub(crate) fn migrate(db: &mut Connection, path: &Path) -> Result<(), PersistenceError> {
    if current_version(db)? == LATEST {
        return Ok(());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current = current_version(&tx)?;
    if current == LATEST {
        return Ok(());
    }
    if current == 0 {
        tx.execute_batch("CREATE TABLE grdb_migrations (identifier TEXT NOT NULL PRIMARY KEY);")?;
    } else {
        // Back up through another connection while the writer lock protects the source.
        let source = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        backup(&source, &path.with_file_name("backups"), current)?;
    }
    apply(&tx, current, LATEST)?;
    tx.commit()?;
    Ok(())
}

fn apply(db: &Connection, current: u32, target: u32) -> Result<(), PersistenceError> {
    let mut applied = current;
    for section in include_str!("migrations.sql").split("-- v").skip(1) {
        let (number, sql) = section.split_once('\n').expect("versioned SQL migration");
        let version = number
            .trim()
            .parse::<u32>()
            .expect("valid migration version");
        if version <= current || version > target {
            continue;
        }
        assert_eq!(version, applied + 1);
        db.execute_batch(sql)?;
        if version == 12 {
            super::files::migrate_stack_search(db)?;
        }
        if version == 18 {
            migrate_agent_sources(db)?;
        }
        if version == 20 {
            crate::recognition::normalize_legacy_ocr(db)?;
        }
        db.execute(
            "INSERT INTO grdb_migrations(identifier) VALUES (?)",
            [format!("v{version}")],
        )?;
        applied = version;
    }
    assert_eq!(applied, target);
    Ok(())
}

fn migrate_agent_sources(db: &Connection) -> Result<(), PersistenceError> {
    let mut stmt = db.prepare("SELECT clientKey, executablePath FROM agentClient WHERE clientKey GLOB 'helper:*' AND executablePath IS NOT NULL")?;
    let mut sessions = stmt.query([])?;
    while let Some(row) = sessions.next()? {
        let key: String = row.get(0)?;
        let path: String = row.get(1)?;
        let raw_name = path
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .to_lowercase();
        let name = raw_name
            .strip_suffix(".exe")
            .unwrap_or(&raw_name)
            .to_owned();
        let interpreter = match name.as_str() {
            "nodejs" => "node",
            n if n.starts_with("python3.") => "python3",
            n if n.starts_with("python2.") => "python2",
            n => n,
        };
        let old = format!("agent.{}", sha256_hex(key.as_bytes()));
        let new = format!(
            "agent.{}",
            sha256_hex(format!("runtime:{interpreter}").as_bytes())
        );
        db.execute("UPDATE item SET legacyAgentSource = sourceApp, sourceApp = ?, sourceAppName = ? WHERE sourceApp = ?", params![new, interpreter, old])?;
    }
    db.execute(
        "DELETE FROM agentClient WHERE clientKey GLOB 'helper:*'",
        [],
    )?;
    Ok(())
}

fn backup(db: &Connection, directory: &Path, version: u32) -> Result<PathBuf, PersistenceError> {
    lifecycle::ensure_directory(directory)?;
    let lock = lifecycle::open_lock(&lifecycle::directory_lock_path(directory))?;
    lock.lock()?;
    let partial = tempfile::Builder::new()
        .prefix("wdrop-")
        .suffix(".partial")
        .tempfile_in(directory)?
        .into_temp_path();
    let time = Utc::now().format("%Y%m%dT%H%M%S%.9fZ");
    let destination = directory.join(format!("wdrop-{time}-v{version}.sqlite"));
    db.backup(MAIN_DB, &partial, NO_PROGRESS)?;
    let snapshot = Connection::open_with_flags(&partial, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    if current_version(&snapshot)? != version {
        return Err(PersistenceError::UnrecognizedSchema);
    }
    drop(snapshot);
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&partial)?
        .sync_all()?;
    partial
        .persist_noclobber(&destination)
        .map_err(|e| e.error)?;
    lock.sync_all()?;
    prune_backups(directory);
    Ok(destination)
}

/// A restart may follow interruption either during backup or after COMMIT.
/// Skip pruning when a live backup owns the directory.
pub(crate) fn reconcile_backups(directory: &Path) {
    if !matches!(lifecycle::directory(directory), Ok(true)) {
        return;
    }
    if let Ok(lock) = lifecycle::open_lock(&lifecycle::directory_lock_path(directory))
        && lock.try_lock().is_ok()
    {
        prune_backups(directory);
    }
}

fn prune_backups(directory: &Path) {
    let Ok(files) = fs::read_dir(directory) else {
        return;
    };
    let mut snapshots = Vec::new();
    for file in files.flatten() {
        let path = file.path();
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        if !name.starts_with("wdrop-") || !file.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        if name.ends_with(".partial")
            || name.ends_with(".partial-journal")
            || name.ends_with(".partial-shm")
            || name.ends_with(".partial-wal")
        {
            let _ = fs::remove_file(path);
        } else if name.ends_with(".sqlite")
            && let Ok(created) = file.metadata().and_then(|meta| meta.modified())
        {
            snapshots.push((created, path));
        }
    }
    snapshots.sort_unstable_by(|a, b| b.cmp(a));
    for (index, (created, path)) in snapshots.into_iter().enumerate() {
        if index >= 3
            || created
                .elapsed()
                .is_ok_and(|elapsed| elapsed > Duration::from_secs(30 * 86_400))
        {
            let _ = fs::remove_file(path);
        }
    }
}

impl crate::DatabaseWriter {
    pub fn backup(&self) -> Result<PathBuf, PersistenceError> {
        let _operation = self.file_operation_guard()?;
        backup(&self.connection, &self.root.join("backups"), LATEST)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DatabaseReader, DatabaseWriter, Representation};

    fn legacy(path: &Path) -> Connection {
        let db = Connection::open(path).unwrap();
        db.execute_batch("CREATE TABLE grdb_migrations (identifier TEXT NOT NULL PRIMARY KEY);")
            .unwrap();
        apply(&db, 0, 18).unwrap();
        db.execute_batch("PRAGMA journal_mode = WAL;
            INSERT INTO item (id, zone, storage, kind, title, searchText, isSensitive, isPreviewOnly, createdAt, lastUsedAt, useCount, syncVersion)
            VALUES (randomblob(16),'clipboard','copy','text','Before','Before',0,0,'2026-12-10 12:00:00.000','2026-12-10 12:00:00.000',0,0);
            INSERT INTO representation VALUES (1,0,0,'public.utf8-plain-text',CAST('Before' AS BLOB));").unwrap();
        db
    }

    #[test]
    fn upgrade_backs_up_committed_wal_data_and_preserves_original_formats() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wdrop.sqlite");
        let db = legacy(&path);
        let writer = DatabaseWriter::open(&path).unwrap();
        assert_eq!(current_version(&db).unwrap(), 20);
        assert_eq!(
            db.query_row(
                "SELECT totalBytes FROM itemRepSize WHERE itemRowID=1",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            6
        );
        writer.save_clipboard_text("After", None, None).unwrap();
        drop(writer);
        drop(DatabaseWriter::open(&path).unwrap());
        let files = fs::read_dir(dir.path().join("backups"))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(files.len(), 1);
        let before = DatabaseReader::open(&files[0].path()).unwrap();
        assert_eq!(current_version(&before.connection).unwrap(), 18);
        assert_eq!(
            before.representations(1).unwrap(),
            [Representation::plain_text("Before")]
        );
        assert_eq!(before.recent_items("clipboard", 10).unwrap().len(), 1);
        assert_eq!(
            DatabaseReader::open(&path)
                .unwrap()
                .recent_items("clipboard", 10)
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn v20_normalizes_legacy_ocr_and_refreshes_the_full_text_index() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wdrop.sqlite");
        let db = legacy(&path);
        db.execute(
            "UPDATE item SET kind='image', recognizedText=? WHERE rowID=1",
            ["年 人 百 万"],
        )
        .unwrap();

        let writer = DatabaseWriter::open(&path).unwrap();
        assert_eq!(current_version(&db).unwrap(), 20);
        let text: String = db
            .query_row("SELECT recognizedText FROM item WHERE rowID=1", [], |row| {
                row.get(0)
            })
            .unwrap();
        let matches: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM item_fts WHERE item_fts MATCH ?",
                ["\"年人百万\""],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(text, "年人百万");
        assert_eq!(matches, 1);
        drop(writer);
    }

    #[test]
    fn late_migration_failure_rolls_back_schema_and_rows_and_can_retry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wdrop.sqlite");
        let db = legacy(&path);
        db.execute_batch("CREATE INDEX collectionItem_on_itemRowID_addedAt ON item(title)")
            .unwrap();
        assert!(matches!(
            DatabaseWriter::open(&path),
            Err(PersistenceError::Sqlite(_))
        ));
        assert_eq!(current_version(&db).unwrap(), 18);
        assert!(!db.table_exists(None, "itemRepSize").unwrap());
        db.execute_batch(
            "UPDATE item SET title='Intact'; DROP INDEX collectionItem_on_itemRowID_addedAt",
        )
        .unwrap();
        let reader = DatabaseReader::open(&path).unwrap();
        assert_eq!(
            reader.search_items("clipboard", "Intact", 10).unwrap()[0].row_id,
            1
        );
        drop(DatabaseWriter::open(&path).unwrap());
        assert_eq!(current_version(&db).unwrap(), 20);
        assert_eq!(
            reader.representations(1).unwrap(),
            [Representation::plain_text("Before")]
        );
    }

    #[test]
    fn writer_rejects_future_or_incomplete_histories_before_changing_anything() {
        for version in ["v21", "v17a", "v0"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("wdrop.sqlite");
            let db = legacy(&path);
            db.execute("INSERT INTO grdb_migrations VALUES (?)", [version])
                .unwrap();
            let reader = DatabaseReader::open(&path).unwrap();
            let before = reader.data_version().unwrap();
            match (version, DatabaseWriter::open(&path)) {
                ("v21", Err(PersistenceError::NewerDatabase { found: 21, .. })) => {}
                ("v17a" | "v0", Err(PersistenceError::UnrecognizedSchema)) => {}
                _ => panic!("unexpected result for {version}"),
            }
            assert_eq!(reader.data_version().unwrap(), before);
            assert!(!dir.path().join("backups").exists());
            assert_eq!(
                reader.representations(1).unwrap(),
                [Representation::plain_text("Before")]
            );
        }
    }
}
