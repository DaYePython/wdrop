use crate::{DatabaseReader, DatabaseWriter, PersistenceError, writer::timestamp};
use chrono::{TimeDelta, Utc};
use rusqlite::params;
use std::{
    collections::HashSet,
    fs,
    io::{Error, ErrorKind},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const IDLE_SUGGESTION: TimeDelta = TimeDelta::days(1);
const EXPORT_RETENTION: Duration = Duration::from_secs(24 * 60 * 60);
const UNDO_PERIOD: TimeDelta = TimeDelta::hours(1);
const LARGEST_COUNT: usize = 10;

/// Database and file usage displayed by the Storage settings page.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct StorageUsage {
    pub database: i64,
    pub content: i64,
    pub cache: i64,
    pub clearable_cache: i64,
    pub areas: Vec<(String, u64, i64)>,
    pub kinds: Vec<(String, u64, i64)>,
    pub largest: Vec<(String, i64)>,
    /// Identity and deletion state from the same snapshot as each displayed size.
    pub largest_ids: Vec<Option<(i64, uuid::Uuid, bool)>>,
    pub idle_count: u64,
    pub idle_bytes: i64,
}

impl DatabaseReader {
    /// Read item statistics and allocated file sizes without modifying the database.
    pub fn storage_usage(&self) -> Result<StorageUsage, PersistenceError> {
        let database =
            self.connection.path().map(PathBuf::from).ok_or_else(|| {
                io_error(ErrorKind::InvalidInput, "database has no filesystem path")
            })?;
        let root = database.parent().ok_or_else(|| {
            io_error(
                ErrorKind::InvalidInput,
                "database path has no parent directory",
            )
        })?;
        let mut usage = StorageUsage {
            areas: ["clipboard", "shelf", "library", "recentlyDeleted"]
                .into_iter()
                .map(|area| (area.to_owned(), 0, 0))
                .collect(),
            ..StorageUsage::default()
        };

        usage.database = allocated_file(&database)?
            .saturating_add(allocated_file(&append_suffix(&database, "-wal"))?)
            .saturating_add(allocated_file(&append_suffix(&database, "-shm"))?)
            .saturating_add(allocated_directory_contents(&root.join("backups"))?);
        usage.content = allocated_directory_contents(&root.join("blobs"))?;

        let thumbnails = allocated_directory_contents(&root.join("thumbnails"))?;
        let outbox = outbox_usage(&root.join("outbox"), SystemTime::now())?;
        usage.cache = thumbnails.saturating_add(outbox.total);
        usage.clearable_cache = thumbnails.saturating_add(outbox.expired);
        read_item_usage(&self.connection, &mut usage)?;
        Ok(usage)
    }
}

impl DatabaseWriter {
    /// Remove all thumbnails and exports older than the 24-hour delivery window.
    pub fn clear_cache(&self) -> Result<(), PersistenceError> {
        let _operation = self.file_operation_guard()?;
        let thumbnails = self.root.join("thumbnails");
        if safe_directory(&self.root, &thumbnails)? {
            for entry in fs::read_dir(&thumbnails)? {
                let entry = entry?;
                remove_entry_without_following_symlinks(&entry.path())?;
            }
        }
        remove_expired_exports(&self.root, SystemTime::now())
    }

    /// Mark currently idle, space-using shelf rows as deleted so the action remains undoable.
    pub fn remove_idle_shelf(&self) -> Result<(), PersistenceError> {
        let marked_at = timestamp(Utc::now());
        let cutoff = timestamp(Utc::now() - IDLE_SUGGESTION);
        let idle_before = sql_date_before("item.lastUsedAt", "?2");
        let tx = self.transaction()?;
        tx.execute(
            &format!("UPDATE item SET deletedAt = ?1 WHERE rowID IN (
                SELECT item.rowID FROM item
                WHERE item.zone = 'shelf' AND item.parentRowID IS NULL
                    AND item.deletedAt IS NULL AND {idle_before}
                    AND ((CASE WHEN item.blobHash IS NOT NULL THEN COALESCE(item.byteSize, 0) ELSE 0 END)
                        + (SELECT COALESCE(SUM(CASE WHEN child.blobHash IS NOT NULL
                                THEN COALESCE(child.byteSize, 0) ELSE 0 END), 0)
                           FROM item child WHERE child.parentRowID = item.rowID)
                        + COALESCE((SELECT totalBytes FROM itemRepSize WHERE itemRowID = item.rowID), 0)) > 0
            ) AND deletedAt IS NULL"),
            params![marked_at, cutoff],
        )?;
        tx.execute(
            "UPDATE item SET deletedAt = (SELECT parent.deletedAt FROM item parent
                WHERE parent.rowID = item.parentRowID)
                WHERE parentRowID IN (SELECT rowID FROM item
                WHERE zone = 'shelf' AND parentRowID IS NULL AND deletedAt = ?1)",
            [&marked_at],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Permanently remove deleted library entries and reclaim unreferenced stored content.
    /// Referenced files and blobs still used by other entries are left untouched.
    pub fn empty_recently_deleted(&self) -> Result<(), PersistenceError> {
        let _operation = self.file_operation_guard()?;
        let tx = self.transaction()?;
        tx.execute(
            "DELETE FROM item WHERE parentRowID IN (
                SELECT rowID FROM item WHERE zone = 'library' AND deletedAt IS NOT NULL
                    AND parentRowID IS NULL
            )",
            [],
        )?;
        tx.execute(
            "DELETE FROM item WHERE zone = 'library' AND deletedAt IS NOT NULL
                AND parentRowID IS NULL",
            [],
        )?;
        tx.commit()?;
        self.reclaim_unused_content()?;
        Ok(())
    }

    /// Apply scheduled shelf and recently-deleted retention and expire old exports.
    /// Keep blobs for active and undoable rows, and defer reclamation during recovery.
    pub fn clean_storage(
        &self,
        shelf_idle_days: i64,
        recently_deleted_days: i64,
    ) -> Result<(), PersistenceError> {
        let _operation = self.file_operation_guard()?;
        let now = Utc::now();
        let deleted_shelf_cutoff = timestamp(now - UNDO_PERIOD);
        let idle_cutoff = (shelf_idle_days > 0)
            .then(|| TimeDelta::try_days(shelf_idle_days))
            .flatten()
            .and_then(|age| now.checked_sub_signed(age))
            .map(timestamp);
        let retention_days = recently_deleted_days.max(1);
        let deleted_library_cutoff = TimeDelta::try_days(retention_days)
            .and_then(|age| now.checked_sub_signed(age))
            .map(timestamp);
        let deleted_shelf_before = sql_date_before("deletedAt", "?1");
        let idle_before = sql_date_before("lastUsedAt", "?1");
        let deleted_library_before = sql_date_before("deletedAt", "?1");

        let tx = self.transaction()?;
        tx.execute(
            &format!("DELETE FROM item WHERE zone = 'shelf' AND parentRowID IS NULL AND {deleted_shelf_before}"),
            [&deleted_shelf_cutoff],
        )?;
        if let Some(cutoff) = idle_cutoff {
            tx.execute(
                &format!(
                    "DELETE FROM item WHERE zone = 'shelf' AND parentRowID IS NULL
                    AND deletedAt IS NULL AND {idle_before}"
                ),
                [&cutoff],
            )?;
        }
        if let Some(cutoff) = deleted_library_cutoff {
            tx.execute(
                &format!(
                    "DELETE FROM item WHERE zone = 'library' AND parentRowID IS NULL
                    AND {deleted_library_before}"
                ),
                [&cutoff],
            )?;
        }
        tx.commit()?;

        self.reclaim_unused_content()?;

        remove_expired_exports(&self.root, SystemTime::now())
    }

    pub(crate) fn reclaim_unused_content(&self) -> Result<(), PersistenceError> {
        let tx = self.transaction()?;
        let hashes = tx
            .prepare("SELECT DISTINCT blobHash FROM item WHERE blobHash IS NOT NULL")?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<HashSet<_>, _>>()?;
        remove_unused_content(&self.root, &hashes)?;
        reconcile_thumbnails(&tx, &self.root)?;
        tx.commit()?;
        Ok(())
    }
}

fn read_item_usage(
    connection: &rusqlite::Connection,
    usage: &mut StorageUsage,
) -> Result<(), PersistenceError> {
    let snapshot = connection.unchecked_transaction()?;
    let columns = table_columns(&snapshot, "item")?;
    let has = |name: &str| columns.iter().any(|column| column == name);
    let parent = if has("parentRowID") {
        "item.parentRowID IS NULL"
    } else {
        "1"
    };
    let deleted = if has("deletedAt") {
        "item.deletedAt IS NOT NULL"
    } else {
        "0"
    };
    let deleted_filter = if has("deletedAt") {
        "item.deletedAt IS NULL OR item.zone = 'library'"
    } else {
        "1"
    };
    let idle = if has("lastUsedAt") {
        format!(
            "CASE WHEN {} THEN 1 ELSE 0 END",
            sql_date_before("item.lastUsedAt", "?1")
        )
    } else {
        "0".to_owned()
    };
    let own_blob_size = if has("blobHash") && has("byteSize") {
        "CASE WHEN item.blobHash IS NOT NULL THEN COALESCE(item.byteSize, 0) ELSE 0 END"
    } else {
        "0"
    };
    let child_size = if has("parentRowID") && has("blobHash") && has("byteSize") {
        "(SELECT COALESCE(SUM(CASE WHEN child.blobHash IS NOT NULL
            THEN COALESCE(child.byteSize, 0) ELSE 0 END), 0)
         FROM item child WHERE child.parentRowID = item.rowID)"
    } else {
        "0"
    };
    let representation_size = if table_exists(&snapshot, "itemRepSize")? {
        "COALESCE((SELECT totalBytes FROM itemRepSize WHERE itemRowID = item.rowID), 0)"
    } else if table_exists(&snapshot, "representation")? {
        "COALESCE((SELECT SUM(length(data)) FROM representation WHERE itemRowID = item.rowID), 0)"
    } else {
        "0"
    };
    let sql = format!(
        "SELECT item.zone, item.kind, {deleted} AS is_deleted, {idle} AS is_idle,
            ({own_blob_size} + {child_size} + {representation_size}) AS stored,
            item.rowID
         FROM item WHERE {parent} AND ({deleted_filter})"
    );
    let idle_cutoff = timestamp(Utc::now() - IDLE_SUGGESTION);
    let mut statement = snapshot.prepare(&sql)?;
    let mut rows = if has("lastUsedAt") {
        statement.query([&idle_cutoff])?
    } else {
        statement.query([])?
    };
    let mut kinds = std::collections::BTreeMap::<String, (u64, i64)>::new();
    let mut largest = Vec::<(i64, i64)>::new();

    while let Some(row) = rows.next()? {
        let zone: String = row.get(0)?;
        let kind: String = row.get(1)?;
        let is_deleted: bool = row.get(2)?;
        let is_idle: bool = row.get(3)?;
        let stored: i64 = row.get(4)?;
        let Some(area) = area_index(&zone, is_deleted) else {
            continue;
        };
        usage.areas[area].1 = usage.areas[area].1.saturating_add(1);
        usage.areas[area].2 = usage.areas[area].2.saturating_add(stored.max(0));

        if area == 1 && stored > 0 && is_idle {
            usage.idle_count = usage.idle_count.saturating_add(1);
            usage.idle_bytes = usage.idle_bytes.saturating_add(stored);
        }
        if stored <= 0 {
            continue;
        }
        if known_kind(&kind) {
            let bucket = kinds.entry(kind).or_default();
            bucket.0 = bucket.0.saturating_add(1);
            bucket.1 = bucket.1.saturating_add(stored);
        }
        let row_id: i64 = row.get(5)?;
        if largest.len() < LARGEST_COUNT || stored > largest.last().map_or(0, |entry| entry.1) {
            let index = largest
                .iter()
                .position(|entry| entry.1 < stored)
                .unwrap_or(largest.len());
            largest.insert(index, (row_id, stored));
            largest.truncate(LARGEST_COUNT);
        }
    }

    drop(rows);
    drop(statement);
    usage.kinds = kinds
        .into_iter()
        .map(|(kind, (count, bytes))| (kind, count, bytes))
        .collect();
    usage
        .kinds
        .sort_by_key(|bucket| std::cmp::Reverse(bucket.2));
    let safe_title = if has("isSensitive") {
        "CASE WHEN isSensitive THEN 'Sensitive content' ELSE title END"
    } else {
        "title"
    };
    let uuid = if has("id") { "item.id" } else { "NULL" };
    for (row_id, bytes) in largest {
        let (title, id, deleted) = snapshot.query_row(
            &format!("SELECT {safe_title}, {uuid}, {deleted} FROM item WHERE rowID = ?1"),
            [row_id],
            |row| Ok((row.get(0)?, row.get::<_, Option<[u8; 16]>>(1)?, row.get(2)?)),
        )?;
        usage.largest.push((title, bytes));
        usage
            .largest_ids
            .push(id.map(|id| (row_id, uuid::Uuid::from_bytes(id), deleted)));
    }
    snapshot.commit()?;
    Ok(())
}

fn area_index(zone: &str, is_deleted: bool) -> Option<usize> {
    if is_deleted {
        return (zone == "library").then_some(3);
    }
    match zone {
        "clipboard" => Some(0),
        "shelf" => Some(1),
        "library" => Some(2),
        _ => None,
    }
}

fn known_kind(kind: &str) -> bool {
    matches!(
        kind,
        "image"
            | "video"
            | "audio"
            | "pdf"
            | "document"
            | "spreadsheet"
            | "presentation"
            | "code"
            | "archive"
            | "installer"
            | "app"
            | "folder"
            | "text"
            | "richText"
            | "link"
            | "color"
            | "file"
    )
}

fn sql_date_before(column: &str, parameter: &str) -> String {
    format!(
        "((typeof({column}) IN ('integer', 'real') AND {column} < CAST(strftime('%s', {parameter}) AS REAL))
            OR (typeof({column}) NOT IN ('integer', 'real') AND {column} < {parameter}))"
    )
}

#[derive(Default)]
struct OutboxUsage {
    total: i64,
    expired: i64,
}

fn outbox_usage(path: &Path, now: SystemTime) -> Result<OutboxUsage, PersistenceError> {
    if !safe_directory(path.parent().unwrap_or(Path::new(".")), path)? {
        return Ok(OutboxUsage::default());
    }
    let cutoff = now.checked_sub(EXPORT_RETENTION).unwrap_or(UNIX_EPOCH);
    let mut usage = OutboxUsage::default();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if is_symlink(&entry.path())? {
            continue;
        }
        let size = allocated_tree(&entry.path())?;
        usage.total = usage.total.saturating_add(size);
        let created = fs::symlink_metadata(entry.path())
            .and_then(|metadata| metadata.created())
            .unwrap_or(now);
        if created < cutoff {
            usage.expired = usage.expired.saturating_add(size);
        }
    }
    Ok(usage)
}

fn remove_expired_exports(root: &Path, now: SystemTime) -> Result<(), PersistenceError> {
    let outbox = root.join("outbox");
    if !safe_directory(root, &outbox)? {
        return Ok(());
    }
    let cutoff = now.checked_sub(EXPORT_RETENTION).unwrap_or(UNIX_EPOCH);
    for entry in fs::read_dir(&outbox)? {
        let entry = entry?;
        if is_symlink(&entry.path())? {
            continue;
        }
        let created = fs::symlink_metadata(entry.path())
            .and_then(|metadata| metadata.created())
            .unwrap_or(now);
        if created < cutoff {
            remove_entry_without_following_symlinks(&entry.path())?;
        }
    }
    Ok(())
}

fn reconcile_thumbnails(db: &rusqlite::Connection, root: &Path) -> Result<(), PersistenceError> {
    let directory = root.join("thumbnails");
    if !safe_directory(root, &directory)? {
        return Ok(());
    }
    let mut active = HashSet::new();
    let mut images = db.prepare(
        "SELECT DISTINCT contentHash FROM item WHERE kind='image'
        AND deletedAt IS NULL AND NOT isSensitive AND contentHash IS NOT NULL",
    )?;
    for hash in images.query_map([], |row| row.get::<_, String>(0))? {
        let digest = wdrop_domain::sha256_hex(format!("clip:{}", hash?).as_bytes());
        active.insert(digest[..32].to_owned());
    }
    let mut total = 0u64;
    let mut kept = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let meta = entry.metadata()?;
        let modified = meta.modified()?;
        if name.ends_with(".tmp")
            && modified
                .elapsed()
                .is_ok_and(|age| age > Duration::from_secs(300))
        {
            fs::remove_file(entry.path())?;
        } else if name.ends_with(".wthumb") {
            if name
                .split_once('-')
                .is_some_and(|(prefix, _)| active.contains(prefix))
            {
                kept.push((modified, entry.path(), meta.len()));
                total = total.saturating_add(meta.len());
            } else {
                fs::remove_file(entry.path())?;
            }
        }
    }
    // Swift's DiskThumbnailCache evicts the oldest entries from 64 to 48 MiB.
    if total > 64 * 1024 * 1024 {
        kept.sort_unstable();
        for (_, path, bytes) in kept {
            if total <= 48 * 1024 * 1024 {
                break;
            }
            fs::remove_file(path)?;
            total = total.saturating_sub(bytes);
        }
    }
    Ok(())
}

fn remove_unused_content(root: &Path, hashes: &HashSet<String>) -> Result<(), PersistenceError> {
    let blobs = root.join("blobs");
    if root.join("SetAside/.in-progress").try_exists()?
        || !safe_directory(root, &blobs)?
        || has_entries_or_is_unsafe(&blobs.join(".pending-moves"))?
        || has_entries_or_is_unsafe(&blobs.join(".staging"))?
    {
        return Ok(());
    }

    for prefix in fs::read_dir(&blobs)? {
        let prefix = prefix?;
        let prefix_path = prefix.path();
        let prefix_name = prefix.file_name();
        let Some(prefix_name) = prefix_name.to_str() else {
            continue;
        };
        if prefix_name.len() != 2
            || !prefix_name.bytes().all(|byte| byte.is_ascii_hexdigit())
            || prefix.file_type()?.is_symlink()
            || !prefix.file_type()?.is_dir()
        {
            continue;
        }
        for blob in fs::read_dir(&prefix_path)? {
            let blob = blob?;
            let blob_path = blob.path();
            let Some(hash) = blob.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let file_type = blob.file_type()?;
            if hash.len() != 64
                || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
                || !hash.starts_with(prefix_name)
                || file_type.is_symlink()
                || hashes.contains(&hash)
            {
                continue;
            }
            remove_entry_without_following_symlinks(&blob_path)?;
        }
    }
    Ok(())
}

/// A populated or symlinked recovery directory makes orphan removal unsafe.
fn has_entries_or_is_unsafe(path: &Path) -> Result<bool, PersistenceError> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => Ok(true),
        Ok(_) => Ok(fs::read_dir(path)?.next().is_some()),
    }
}

fn allocated_file(path: &Path) -> Result<i64, PersistenceError> {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return Ok(0);
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Ok(0);
    }
    Ok(allocated_bytes(&metadata))
}

fn allocated_directory_contents(path: &Path) -> Result<i64, PersistenceError> {
    let Some(root) = path.parent() else {
        return Ok(0);
    };
    if !safe_directory(root, path)? {
        return Ok(0);
    }
    let mut total = 0_i64;
    for entry in fs::read_dir(path)? {
        total = total.saturating_add(allocated_tree(&entry?.path())?);
    }
    Ok(total)
}

fn allocated_tree(path: &Path) -> Result<i64, PersistenceError> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Ok(0);
    }
    let mut total = allocated_bytes(&metadata);
    if metadata.is_dir() {
        for entry in fs::read_dir(path)? {
            total = total.saturating_add(allocated_tree(&entry?.path())?);
        }
    }
    Ok(total)
}

fn allocated_bytes(metadata: &fs::Metadata) -> i64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (metadata.blocks() as i64).saturating_mul(512)
    }
    #[cfg(not(unix))]
    {
        metadata.len().min(i64::MAX as u64) as i64
    }
}

fn safe_directory(root: &Path, path: &Path) -> Result<bool, PersistenceError> {
    if !root_is_directory(root)? {
        return Ok(false);
    }
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(metadata.is_dir() && !metadata.file_type().is_symlink()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn root_is_directory(root: &Path) -> Result<bool, PersistenceError> {
    match fs::symlink_metadata(root) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => Ok(true),
        Ok(_) => Err(io_error(
            ErrorKind::InvalidInput,
            "storage root must be a real directory",
        )
        .into()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn is_symlink(path: &Path) -> Result<bool, PersistenceError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(metadata.file_type().is_symlink()),
        Err(error) => Err(error.into()),
    }
}

fn remove_entry_without_following_symlinks(path: &Path) -> Result<(), PersistenceError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() {
        return Ok(());
    }
    if metadata.is_dir() {
        fs::remove_dir_all(path)?;
    } else {
        fs::remove_file(path)?;
    }
    Ok(())
}

fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn table_exists(connection: &rusqlite::Connection, table: &str) -> Result<bool, rusqlite::Error> {
    connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )
}

fn table_columns(
    connection: &rusqlite::Connection,
    table: &str,
) -> Result<Vec<String>, rusqlite::Error> {
    let mut statement = connection.prepare(&format!("PRAGMA table_info({table})"))?;
    statement
        .query_map([], |row| row.get::<_, String>(1))?
        .collect()
}

fn io_error(kind: ErrorKind, message: &str) -> Error {
    Error::new(kind, message.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use tempfile::tempdir;

    fn item(
        writer: &DatabaseWriter,
        zone: &str,
        title: &str,
        kind: &str,
        bytes: Option<i64>,
        sensitive: bool,
        last_used: &str,
        deleted: Option<&str>,
        storage: &str,
    ) -> i64 {
        writer
            .connection
            .execute(
                "INSERT INTO item (id, zone, storage, kind, title, searchText, blobHash, byteSize,
                    isSensitive, isPreviewOnly, createdAt, lastUsedAt, useCount, syncVersion, deletedAt)
                 VALUES (randomblob(16), ?1, ?2, ?3, ?4, '', ?5, ?6, ?7, 0,
                    '2026-12-01 00:00:00.000', ?8, 0, 0, ?9)",
                params![
                    zone,
                    storage,
                    kind,
                    title,
                    (storage != "reference" && bytes.is_some()).then_some("blob"),
                    bytes,
                    sensitive,
                    last_used,
                    deleted
                ],
            )
            .unwrap();
        writer.connection.last_insert_rowid()
    }

    #[test]
    fn reads_areas_kinds_largest_idle_and_zero_size_rows() {
        let directory = tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&database).unwrap();
        let old = timestamp(Utc::now() - TimeDelta::days(2));
        item(
            &writer,
            "library",
            "regular",
            "pdf",
            Some(1_000),
            false,
            &old,
            None,
            "copy",
        );
        item(
            &writer,
            "shelf",
            "secret title",
            "document",
            Some(300),
            true,
            &old,
            None,
            "moved",
        );
        item(
            &writer,
            "shelf",
            "reference",
            "file",
            Some(900),
            false,
            &old,
            None,
            "reference",
        );
        item(
            &writer,
            "library",
            "deleted title",
            "image",
            Some(100),
            false,
            &old,
            Some(&timestamp(Utc::now())),
            "copy",
        );
        item(
            &writer,
            "clipboard",
            "waiting for undo",
            "text",
            Some(500),
            false,
            &old,
            Some(&timestamp(Utc::now())),
            "copy",
        );
        let clipboard = item(
            &writer,
            "clipboard",
            "formats",
            "image",
            None,
            false,
            &old,
            None,
            "copy",
        );
        writer.connection.execute(
            "INSERT INTO representation (itemRowID, itemIndex, position, type, data) VALUES (?1, 0, 0, 'image', zeroblob(25))",
            [clipboard],
        ).unwrap();
        drop(writer);

        let reader = DatabaseReader::open(&database).unwrap();
        let usage = reader.storage_usage().unwrap();
        assert_eq!(
            usage.areas,
            [
                ("clipboard".into(), 1, 25),
                ("shelf".into(), 2, 300),
                ("library".into(), 1, 1_000),
                ("recentlyDeleted".into(), 1, 100),
            ]
        );
        assert_eq!(usage.idle_count, 1);
        assert_eq!(usage.idle_bytes, 300);
        assert!(usage.kinds.contains(&("image".into(), 2, 125)));
        assert!(usage.kinds.contains(&("pdf".into(), 1, 1_000)));
        assert!(
            usage
                .largest
                .iter()
                .any(|(title, bytes)| title == "Sensitive content" && *bytes == 300)
        );
        assert!(
            usage
                .largest
                .iter()
                .all(|(title, _)| title != "secret title")
        );
        assert_eq!(
            usage.areas.iter().map(|(_, count, _)| count).sum::<u64>(),
            5
        );
        assert!(usage.database > 0);
    }

    #[test]
    fn reads_older_schema_without_materialized_representation_sizes() {
        let directory = tempdir().unwrap();
        let database = directory.path().join("old.sqlite");
        let connection = Connection::open(&database).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE item (
                rowID INTEGER PRIMARY KEY, zone TEXT, storage TEXT, kind TEXT, title TEXT,
                byteSize INTEGER, blobHash TEXT, lastUsedAt TEXT, createdAt TEXT, deletedAt TEXT
             );
             CREATE TABLE representation (itemRowID INTEGER, data BLOB);
             INSERT INTO item(zone,storage,kind,title,lastUsedAt,createdAt)
                VALUES('clipboard','copy','image','old clipboard','2026-12-01','2026-12-01');
             INSERT INTO representation VALUES(1,zeroblob(17));",
            )
            .unwrap();
        drop(connection);

        let usage = DatabaseReader::open(&database)
            .unwrap()
            .storage_usage()
            .unwrap();
        assert_eq!(usage.areas[0], ("clipboard".into(), 1, 17));
    }

    #[test]
    fn numeric_epoch_dates_work_for_usage_and_retention() {
        let directory = tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&database).unwrap();
        let old = (Utc::now() - TimeDelta::days(40)).timestamp() as f64;
        let idle = item(
            &writer,
            "shelf",
            "numeric idle",
            "pdf",
            Some(20),
            false,
            "2026-12-01 00:00:00.000",
            None,
            "copy",
        );
        writer
            .connection
            .execute(
                "UPDATE item SET lastUsedAt=?1 WHERE rowID=?2",
                params![old, idle],
            )
            .unwrap();
        let deleted = item(
            &writer,
            "library",
            "numeric deleted",
            "pdf",
            Some(20),
            false,
            "2026-12-01 00:00:00.000",
            Some("2026-12-01 00:00:00.000"),
            "copy",
        );
        writer
            .connection
            .execute(
                "UPDATE item SET deletedAt=?1 WHERE rowID=?2",
                params![old, deleted],
            )
            .unwrap();

        assert_eq!(
            DatabaseReader::open(&database)
                .unwrap()
                .storage_usage()
                .unwrap()
                .idle_count,
            1
        );
        writer.remove_idle_shelf().unwrap();
        let marked: Option<String> = writer
            .connection
            .query_row("SELECT deletedAt FROM item WHERE rowID=?1", [idle], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(marked.is_some());

        writer.clean_storage(3, 30).unwrap();
        assert_eq!(
            writer
                .connection
                .query_row(
                    "SELECT count(*) FROM item WHERE rowID=?1",
                    [deleted],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
        assert_eq!(
            writer
                .connection
                .query_row("SELECT count(*) FROM item WHERE rowID=?1", [idle], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap(),
            1
        );
    }

    #[test]
    fn manual_actions_are_reversible_where_expected_and_preserve_blobs() {
        let directory = tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&database).unwrap();
        let old = timestamp(Utc::now() - TimeDelta::days(5));
        let idle = item(
            &writer,
            "shelf",
            "idle",
            "pdf",
            Some(50),
            false,
            &old,
            None,
            "moved",
        );
        let deleted = item(
            &writer,
            "library",
            "deleted",
            "pdf",
            Some(50),
            false,
            &old,
            Some(&timestamp(Utc::now())),
            "moved",
        );
        let unique_hash = "ab".to_owned() + &"a".repeat(62);
        writer
            .connection
            .execute(
                "UPDATE item SET blobHash=?1 WHERE rowID=?2",
                params![unique_hash, deleted],
            )
            .unwrap();
        let unique_blob = directory.path().join("blobs/ab").join(&unique_hash);
        fs::create_dir_all(unique_blob.parent().unwrap()).unwrap();
        fs::write(&unique_blob, b"moved original").unwrap();
        let shared_hash = "cd".to_owned() + &"c".repeat(62);
        let active_shared = item(
            &writer,
            "library",
            "active shared",
            "pdf",
            Some(50),
            false,
            &old,
            None,
            "copy",
        );
        let deleted_shared = item(
            &writer,
            "library",
            "deleted shared",
            "pdf",
            Some(50),
            false,
            &old,
            Some(&timestamp(Utc::now())),
            "copy",
        );
        for row_id in [active_shared, deleted_shared] {
            writer
                .connection
                .execute(
                    "UPDATE item SET blobHash=?1 WHERE rowID=?2",
                    params![shared_hash, row_id],
                )
                .unwrap();
        }
        let shared_blob = directory.path().join("blobs/cd").join(&shared_hash);
        fs::create_dir_all(shared_blob.parent().unwrap()).unwrap();
        fs::write(&shared_blob, b"shared original").unwrap();

        writer.remove_idle_shelf().unwrap();
        let deleted_at: Option<String> = writer
            .connection
            .query_row("SELECT deletedAt FROM item WHERE rowID=?1", [idle], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(deleted_at.is_some());
        writer.empty_recently_deleted().unwrap();
        assert_eq!(
            writer
                .connection
                .query_row(
                    "SELECT count(*) FROM item WHERE rowID=?1",
                    [deleted],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
        assert!(!unique_blob.exists());
        assert_eq!(fs::read(&shared_blob).unwrap(), b"shared original");
    }

    #[test]
    fn manual_actions_update_and_remove_stack_members_with_their_parent() {
        let directory = tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&database).unwrap();
        let old = timestamp(Utc::now() - TimeDelta::days(2));
        let idle_stack = item(
            &writer,
            "shelf",
            "idle stack",
            "file",
            None,
            false,
            &old,
            None,
            "copy",
        );
        writer
            .connection
            .execute("UPDATE item SET isStack=1 WHERE rowID=?1", [idle_stack])
            .unwrap();
        writer
            .connection
            .execute(
                "INSERT INTO item (id, zone, storage, kind, title, searchText, blobHash, byteSize,
                    isSensitive, isPreviewOnly, isStack, createdAt, lastUsedAt, useCount, syncVersion, parentRowID)
                 VALUES (randomblob(16), 'shelf', 'moved', 'pdf', 'member', '', 'member-hash', 80,
                    0, 0, 0, ?1, ?1, 0, 0, ?2)",
                params![old, idle_stack],
            )
            .unwrap();
        let deleted_stack = item(
            &writer,
            "library",
            "deleted stack",
            "file",
            None,
            false,
            &old,
            Some(&timestamp(Utc::now())),
            "copy",
        );
        writer
            .connection
            .execute("UPDATE item SET isStack=1 WHERE rowID=?1", [deleted_stack])
            .unwrap();
        writer
            .connection
            .execute(
                "INSERT INTO item (id, zone, storage, kind, title, searchText, isSensitive,
                    isPreviewOnly, isStack, createdAt, lastUsedAt, useCount, syncVersion,
                    deletedAt, parentRowID)
                 VALUES (randomblob(16), 'library', 'reference', 'pdf', 'member', '', 0,
                    0, 0, ?1, ?1, 0, 0, (SELECT deletedAt FROM item WHERE rowID=?2), ?2)",
                params![old, deleted_stack],
            )
            .unwrap();

        writer.remove_idle_shelf().unwrap();
        let deleted_at: String = writer
            .connection
            .query_row(
                "SELECT deletedAt FROM item WHERE rowID=?1",
                [idle_stack],
                |row| row.get(0),
            )
            .unwrap();
        let member_deleted_at: String = writer
            .connection
            .query_row(
                "SELECT deletedAt FROM item WHERE parentRowID=?1",
                [idle_stack],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(deleted_at, member_deleted_at);

        writer.empty_recently_deleted().unwrap();
        assert_eq!(
            writer
                .connection
                .query_row(
                    "SELECT count(*) FROM item WHERE rowID=?1 OR parentRowID=?1",
                    [deleted_stack],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap(),
            0
        );
    }

    #[test]
    fn scheduled_cleanup_obeys_age_and_keeps_originals_and_active_exports() {
        let directory = tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&database).unwrap();
        let now = Utc::now();
        let stale = timestamp(now - TimeDelta::days(40));
        let idle = timestamp(now - TimeDelta::days(5));
        item(
            &writer,
            "shelf",
            "stale shelf",
            "pdf",
            Some(3),
            false,
            &idle,
            None,
            "moved",
        );
        item(
            &writer,
            "shelf",
            "recent shelf",
            "pdf",
            Some(3),
            false,
            &timestamp(now),
            None,
            "copy",
        );
        item(
            &writer,
            "shelf",
            "undo expired",
            "pdf",
            Some(3),
            false,
            &timestamp(now),
            Some(&timestamp(now - TimeDelta::hours(2))),
            "copy",
        );
        item(
            &writer,
            "library",
            "old deletion",
            "pdf",
            Some(3),
            false,
            &stale,
            Some(&stale),
            "moved",
        );
        item(
            &writer,
            "library",
            "recent deletion",
            "pdf",
            Some(3),
            false,
            &stale,
            Some(&timestamp(now - TimeDelta::days(2))),
            "copy",
        );

        let moved = directory.path().join("blobs/ab/moved-original");
        fs::create_dir_all(moved.parent().unwrap()).unwrap();
        fs::write(&moved, b"moved original").unwrap();
        let active_export = directory.path().join("outbox/export.txt");
        fs::create_dir_all(active_export.parent().unwrap()).unwrap();
        fs::write(&active_export, b"active export").unwrap();

        writer.clean_storage(3, 30).unwrap();
        assert_eq!(
            writer
                .connection
                .query_row(
                    "SELECT count(*) FROM item WHERE title='stale shelf'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
        assert_eq!(
            writer
                .connection
                .query_row(
                    "SELECT count(*) FROM item WHERE title='undo expired'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
        assert_eq!(
            writer
                .connection
                .query_row(
                    "SELECT count(*) FROM item WHERE title='old deletion'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
        assert_eq!(
            writer
                .connection
                .query_row(
                    "SELECT count(*) FROM item WHERE title='recent deletion'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            1
        );
        assert_eq!(
            writer
                .connection
                .query_row(
                    "SELECT count(*) FROM item WHERE title='recent shelf'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            1
        );
        assert_eq!(fs::read(&moved).unwrap(), b"moved original");
        assert_eq!(fs::read(&active_export).unwrap(), b"active export");
    }

    #[test]
    fn cleanup_reclaims_only_unreferenced_blobs_and_preserves_shared_files() {
        let directory = tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&database).unwrap();
        let now = Utc::now();
        let stale = timestamp(now - TimeDelta::days(40));
        let active_hash = "ab".to_owned() + &"a".repeat(62);
        let shared_hash = "cd".to_owned() + &"c".repeat(62);
        let orphan_hash = "ef".to_owned() + &"e".repeat(62);
        let active = item(
            &writer,
            "library",
            "active moved",
            "pdf",
            Some(3),
            false,
            &timestamp(now),
            None,
            "moved",
        );
        let expired = item(
            &writer,
            "library",
            "expired copy",
            "pdf",
            Some(3),
            false,
            &stale,
            Some(&stale),
            "copy",
        );
        writer
            .connection
            .execute(
                "UPDATE item SET blobHash=?1 WHERE rowID=?2",
                params![active_hash, active],
            )
            .unwrap();
        writer
            .connection
            .execute(
                "UPDATE item SET blobHash=?1 WHERE rowID=?2",
                params![shared_hash, expired],
            )
            .unwrap();
        let shared_active = item(
            &writer,
            "library",
            "shared active copy",
            "pdf",
            Some(3),
            false,
            &timestamp(now),
            None,
            "copy",
        );
        writer
            .connection
            .execute(
                "UPDATE item SET blobHash=?1 WHERE rowID=?2",
                params![shared_hash, shared_active],
            )
            .unwrap();

        let active_blob = directory.path().join("blobs/ab").join(&active_hash);
        let shared_blob = directory.path().join("blobs/cd").join(&shared_hash);
        let orphan_blob = directory.path().join("blobs/ef").join(&orphan_hash);
        fs::create_dir_all(active_blob.parent().unwrap()).unwrap();
        fs::create_dir_all(shared_blob.parent().unwrap()).unwrap();
        fs::create_dir_all(orphan_blob.parent().unwrap()).unwrap();
        fs::write(&active_blob, b"active moved original").unwrap();
        fs::write(&shared_blob, b"still shared data").unwrap();
        fs::write(&orphan_blob, b"expired data").unwrap();

        writer.clean_storage(3, 30).unwrap();
        assert_eq!(fs::read(&active_blob).unwrap(), b"active moved original");
        assert_eq!(fs::read(&shared_blob).unwrap(), b"still shared data");
        assert!(!orphan_blob.exists());
    }

    #[test]
    fn clear_cache_keeps_symlink_targets_and_content_blobs() {
        let directory = tempdir().unwrap();
        let writer = DatabaseWriter::open(&directory.path().join("wdrop.sqlite")).unwrap();
        let thumbnails = directory.path().join("thumbnails");
        fs::create_dir_all(&thumbnails).unwrap();
        fs::write(thumbnails.join("preview"), b"thumbnail").unwrap();
        let active_export = directory.path().join("outbox/active/export");
        fs::create_dir_all(active_export.parent().unwrap()).unwrap();
        fs::write(&active_export, b"active export").unwrap();
        let external = tempdir().unwrap();
        fs::write(external.path().join("keep"), b"outside").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(external.path(), thumbnails.join("linked")).unwrap();
            std::os::unix::fs::symlink(external.path(), directory.path().join("blobs")).unwrap();
        }

        writer.clear_cache().unwrap();
        remove_unused_content(directory.path(), &HashSet::new()).unwrap();
        assert!(!thumbnails.join("preview").exists());
        assert_eq!(fs::read(&active_export).unwrap(), b"active export");
        assert_eq!(fs::read(external.path().join("keep")).unwrap(), b"outside");
    }

    #[test]
    fn cleanup_leaves_blobs_alone_when_moves_or_staging_may_be_in_progress() {
        let directory = tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&database).unwrap();
        let hash = "ab".to_owned() + &"a".repeat(62);
        let blob = directory.path().join("blobs/ab").join(&hash);
        fs::create_dir_all(blob.parent().unwrap()).unwrap();
        fs::write(&blob, b"possible original").unwrap();
        let pending = directory.path().join("blobs/.pending-moves");
        fs::create_dir_all(&pending).unwrap();
        fs::write(pending.join(&hash), b"source path").unwrap();

        writer.clean_storage(0, 30).unwrap();
        assert_eq!(fs::read(&blob).unwrap(), b"possible original");

        fs::remove_dir_all(&pending).unwrap();
        let staging = directory.path().join("blobs/.staging");
        fs::create_dir_all(&staging).unwrap();
        fs::write(staging.join("pending"), b"staged source").unwrap();
        writer.clean_storage(0, 30).unwrap();
        assert_eq!(fs::read(&blob).unwrap(), b"possible original");
    }

    #[test]
    fn cache_and_export_sizes_skip_symlinked_directories() {
        let directory = tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&database).unwrap();
        let external = tempdir().unwrap();
        fs::write(external.path().join("large"), vec![1; 32 * 1024]).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(external.path(), directory.path().join("blobs")).unwrap();
            std::os::unix::fs::symlink(external.path(), directory.path().join("thumbnails"))
                .unwrap();
            std::os::unix::fs::symlink(external.path(), directory.path().join("outbox")).unwrap();
        }
        drop(writer);
        let usage = DatabaseReader::open(&database)
            .unwrap()
            .storage_usage()
            .unwrap();
        assert_eq!(usage.content, 0);
        assert_eq!(usage.cache, 0);
        assert_eq!(usage.clearable_cache, 0);
        assert!(external.path().join("large").exists());
    }

    #[test]
    fn expired_export_removal_uses_age_and_does_not_follow_links() {
        let directory = tempdir().unwrap();
        let root = directory.path();
        let outbox = root.join("outbox");
        fs::create_dir_all(&outbox).unwrap();
        let expired = outbox.join("expired");
        fs::create_dir(&expired).unwrap();
        fs::write(expired.join("file"), b"old").unwrap();
        let external = tempdir().unwrap();
        fs::write(external.path().join("keep"), b"outside").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(external.path(), outbox.join("linked")).unwrap();

        remove_expired_exports(
            root,
            SystemTime::now() + Duration::from_secs(3 * 24 * 60 * 60),
        )
        .unwrap();
        assert!(!expired.exists());
        assert_eq!(fs::read(external.path().join("keep")).unwrap(), b"outside");
    }

    #[test]
    fn item_usage_does_not_read_titles_for_sensitive_items() {
        let directory = tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&database).unwrap();
        item(
            &writer,
            "library",
            "private secret",
            "text",
            Some(32),
            true,
            "2026-12-01 00:00:00",
            None,
            "copy",
        );
        drop(writer);
        let usage = DatabaseReader::open(&database)
            .unwrap()
            .storage_usage()
            .unwrap();
        assert_eq!(usage.largest, [("Sensitive content".into(), 32)]);
    }
}
