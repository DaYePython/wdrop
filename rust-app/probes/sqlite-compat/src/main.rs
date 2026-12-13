use rusqlite::{Connection, OpenFlags, backup::Backup};
use std::{env, error::Error, path::Path};

#[derive(Debug, PartialEq, Eq)]
struct MigrationHistory {
    table: String,
    versions: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
struct DatabaseReport {
    user_version: i64,
    migrations: Option<MigrationHistory>,
    fts5_available: bool,
    tables: Vec<String>,
}

fn snapshot_read_only(source_path: &Path, copy_path: &Path) -> Result<(), Box<dyn Error>> {
    let source = Connection::open_with_flags(source_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut copy = Connection::open(copy_path)?;
    Backup::new(&source, &mut copy)?.run_to_completion(
        64,
        std::time::Duration::from_millis(10),
        None,
    )?;
    Ok(())
}

fn inspect_copy(path: &Path) -> Result<DatabaseReport, Box<dyn Error>> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let user_version = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let tables = {
        let mut statement = connection.prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )?;
        statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?
    };

    let migrations = ["grdb_migrations", "schema_migrations"]
        .into_iter()
        .find(|table| tables.iter().any(|name| name == table))
        .map(|table| read_migrations(&connection, table))
        .transpose()?;

    // Probe FTS5 in the temporary in-memory database so even the inspected copy stays read-only.
    let fts5_available = {
        let probe = Connection::open_in_memory()?;
        probe.execute_batch("CREATE VIRTUAL TABLE temp.__wdrop_fts_probe USING fts5(content)")
            .is_ok()
    };

    Ok(DatabaseReport {
        user_version,
        migrations,
        fts5_available,
        tables,
    })
}

fn read_migrations(connection: &Connection, table: &str) -> rusqlite::Result<MigrationHistory> {
    // GRDB uses grdb_migrations(identifier). Accommodate common schema_migrations layouts too.
    let columns = {
        let mut statement = connection.prepare(&format!("PRAGMA table_info(\"{table}\")"))?;
        statement
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?
    };
    let version_column = ["identifier", "version", "schema_version"]
        .into_iter()
        .find(|column| columns.iter().any(|name| name == column));

    let mut versions = Vec::new();
    if let Some(column) = version_column {
        let mut statement = connection.prepare(&format!(
            "SELECT \"{column}\" FROM \"{table}\" ORDER BY rowid"
        ))?;
        versions = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
    }

    Ok(MigrationHistory {
        table: table.to_owned(),
        versions,
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let Some(source) = args.next() else {
        return Err("usage: sqlite-compat-probe <source.sqlite> <copy.sqlite>".into());
    };
    let Some(copy) = args.next() else {
        return Err("usage: sqlite-compat-probe <source.sqlite> <copy.sqlite>".into());
    };
    if args.next().is_some() {
        return Err("usage: sqlite-compat-probe <source.sqlite> <copy.sqlite>".into());
    }

    let source = Path::new(&source);
    let copy = Path::new(&copy);
    snapshot_read_only(source, copy)?;
    let report = inspect_copy(copy)?;

    println!("SQLite compatibility report for copy: {}", copy.display());
    println!("PRAGMA user_version: {}", report.user_version);
    match report.migrations {
        Some(history) => {
            println!("GRDB migration table: {}", history.table);
            println!("GRDB migrations recorded: {}", history.versions.len());
            println!("Latest recorded migration: {}", history.versions.last().map(String::as_str).unwrap_or("none"));
        }
        None => println!("GRDB migration table: not found"),
    }
    println!("FTS5 available: {}", report.fts5_available);
    println!("Tables:");
    for table in report.tables {
        println!("  {table}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::SystemTime};

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new() -> Self {
            let unique = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = env::temp_dir().join(format!("wdrop-sqlite-probe-{unique}"));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn snapshots_database_and_reports_grdb_history_and_fts5() {
        let dir = TempDir::new();
        let source = dir.0.join("source.sqlite");
        let copy = dir.0.join("copy.sqlite");
        {
            let connection = Connection::open(&source).unwrap();
            connection.execute_batch(
                "PRAGMA user_version = 19;
                 CREATE TABLE grdb_migrations (identifier TEXT NOT NULL PRIMARY KEY);
                 INSERT INTO grdb_migrations(identifier) VALUES ('v18'), ('v19');
                 CREATE TABLE item (id TEXT PRIMARY KEY, title TEXT NOT NULL);
                 INSERT INTO item VALUES ('fixture', 'preserved');
                 CREATE VIRTUAL TABLE item_search USING fts5(title);",
            ).unwrap();
        }

        snapshot_read_only(&source, &copy).unwrap();
        let report = inspect_copy(&copy).unwrap();

        assert_eq!(report.user_version, 19);
        assert_eq!(
            report.migrations,
            Some(MigrationHistory {
                table: "grdb_migrations".to_owned(),
                versions: vec!["v18".to_owned(), "v19".to_owned()],
            })
        );
        assert!(report.fts5_available);
        assert!(report.tables.contains(&"item".to_owned()));
        assert!(report.tables.contains(&"item_search".to_owned()));

        // The probe never writes through the read-only source connection.
        let original = Connection::open_with_flags(&source, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let title: String = original
            .query_row("SELECT title FROM item WHERE id = 'fixture'", [], |row| row.get(0))
            .unwrap();
        assert_eq!(title, "preserved");
        let version: i64 = original.query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap();
        assert_eq!(version, 19);
    }

    #[test]
    fn reports_user_version_when_no_migration_table_exists() {
        let dir = TempDir::new();
        let path = dir.0.join("empty.sqlite");
        let connection = Connection::open(&path).unwrap();
        connection.execute_batch("PRAGMA user_version = 7; CREATE TABLE sample (id INTEGER);").unwrap();
        drop(connection);

        let report = inspect_copy(&path).unwrap();
        assert_eq!(report.user_version, 7);
        assert_eq!(report.migrations, None);
        assert!(report.tables.contains(&"sample".to_owned()));
    }
}
