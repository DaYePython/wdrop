# SQLite compatibility probe

This isolated probe creates a SQLite backup from a source database opened with `SQLITE_OPEN_READ_ONLY`, then inspects the backup. It reports `PRAGMA user_version`, a GRDB migration table when present (`grdb_migrations` or `schema_migrations`), FTS5 availability, and non-internal tables.

It never runs migrations or writes through the source connection. Use a duplicate of a representative wdrop database as input. The destination is created or overwritten by SQLite's backup API.

```sh
cargo test --manifest-path rust-app/probes/sqlite-compat/Cargo.toml
cargo run --manifest-path rust-app/probes/sqlite-compat/Cargo.toml -- /path/to/wdrop.sqlite /tmp/wdrop-copy.sqlite
```

The included tests use disposable fixture databases. They check migration history, FTS5, table discovery, and retained source values. This probe does not establish full application-level schema compatibility or test GRDB-specific query behavior.
