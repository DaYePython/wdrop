use super::{Result, TransferError};
use crate::{AppPaths, PersistenceError, content, migrations};
use rusqlite::{Connection, MAIN_DB, OpenFlags, backup::NO_PROGRESS};
use std::{fs, path::Path};

pub(crate) fn reader(path: &Path) -> Result<Connection> {
    if !path.symlink_metadata()?.is_file() {
        return Err(TransferError::InvalidStore);
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.pragma_update(None, "trusted_schema", false)?;
    Ok(db)
}

pub(crate) fn check(db: &Connection) -> Result<u32> {
    let version = migrations::current_version(db)?;
    if version == 0 || !db.table_exists(None, "item")? {
        return Err(TransferError::InvalidStore);
    }
    let result: String = db.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
    if result != "ok" || db.prepare("PRAGMA foreign_key_check")?.exists([])? {
        return Err(TransferError::InvalidStore);
    }
    Ok(version)
}

pub(crate) fn snapshot(source: &Path, destination: &Path) -> Result<()> {
    reader(source)?.backup(MAIN_DB, destination, NO_PROGRESS)?;
    fs::File::options()
        .write(true)
        .open(destination)?
        .sync_all()?;
    Ok(())
}

pub(crate) fn hashes(db: &Connection) -> Result<Vec<String>> {
    Ok(db
        .prepare("SELECT DISTINCT blobHash FROM item WHERE blobHash IS NOT NULL ORDER BY blobHash")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn verify_blobs(paths: &AppPaths) -> Result<()> {
    let db = reader(&paths.database())?;
    check(&db)?;
    for hash in hashes(&db)? {
        let path = content::blob_path(&paths.root, &hash)?;
        let meta = path.symlink_metadata()?;
        if !meta.is_file() && !meta.is_dir() {
            return Err(TransferError::InvalidStore);
        }
    }
    Ok(())
}

fn project(db: &mut Connection, source: &Path, tables: &[&str]) -> Result<()> {
    let source = source.to_str().ok_or(TransferError::InvalidStore)?;
    db.pragma_update(None, "foreign_keys", true)?;
    db.pragma_update(None, "trusted_schema", false)?;
    db.execute("ATTACH DATABASE ? AS original", [source])?;
    let tx = db.transaction()?;
    tx.pragma_update(None, "defer_foreign_keys", true)?;
    for table in tables {
        let valid: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_list WHERE schema='original' AND name=? AND type='table')",
            [table], |row| row.get(0),
        )?;
        if !valid {
            return Err(TransferError::InvalidStore);
        }
        let columns: String = tx.query_row(
            "SELECT group_concat('src.' || name, ',') FROM pragma_table_info(?, 'main')",
            [table],
            |row| row.get(0),
        )?;
        tx.execute(
            &format!("INSERT INTO main.{table} SELECT {columns} FROM original.{table} AS src"),
            [],
        )?;
    }
    tx.commit()?;
    db.execute_batch("DETACH DATABASE original")?;
    Ok(())
}

pub(super) fn portable(source: &Path, output: &Path) -> Result<(u64, Vec<String>)> {
    if check(&reader(source)?)? != migrations::LATEST {
        return Err(PersistenceError::UnrecognizedSchema.into());
    }
    let mut db = Connection::open(output)?;
    migrations::migrate(&mut db, output)?;
    project(
        &mut db,
        source,
        &["item", "representation", "itemCollection", "collectionItem"],
    )?;
    check(&db)?;
    let count: i64 = db.query_row(
        "SELECT count(*) FROM item WHERE parentRowID IS NULL",
        [],
        |row| row.get(0),
    )?;
    Ok((count as u64, hashes(&db)?))
}

pub(super) fn export_snapshot(paths: &AppPaths, workspace: &Path) -> Result<(u64, Vec<String>)> {
    let copy = workspace.join("snapshot.sqlite");
    snapshot(&paths.database(), &copy)?;
    let mut db = Connection::open(&copy)?;
    if check(&db)? < migrations::LATEST {
        migrations::migrate(&mut db, &copy)?;
    }
    drop(db);
    portable(&copy, &workspace.join("wdrop.sqlite"))
}

pub(crate) fn preserve_local(source: &AppPaths, stage: &AppPaths) -> Result<()> {
    let mut db = Connection::open(stage.database())?;
    db.execute_batch(
        "DELETE FROM agentClient; DELETE FROM agentActivity; DELETE FROM classificationUsage;",
    )?;
    project(
        &mut db,
        &source.database(),
        &["agentClient", "agentActivity", "classificationUsage"],
    )?;
    check(&db)?;
    let lan = source.root.join("lan.sqlite");
    if lan.try_exists()? {
        let copied = stage.root.join("lan.sqlite");
        snapshot(&lan, &copied)?;
        let mut sidecar = Connection::open(copied)?;
        let tx = sidecar.transaction()?;
        tx.execute_batch(
            "UPDATE lan_config SET enabled=0; UPDATE lan_entry SET detached=1, pending=0;",
        )?;
        if tx.table_exists(None, "lan_file")? {
            tx.execute("DELETE FROM lan_file", [])?;
        }
        tx.commit()?;
    }
    Ok(())
}
