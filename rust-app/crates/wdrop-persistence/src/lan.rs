//! Pair-scoped change tracking for the writable Clipboard store.
use crate::{
    DatabaseWriter, PersistenceError, Representation, content, representations::Entry,
    writer::Capture,
};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use std::path::Path;
use uuid::Uuid;
use wdrop_domain::{Item, Zone, contains_sensitive_content};

mod media;
pub(crate) use media::snapshot_files;
pub use media::{Body, MAX_MEDIA_BYTES, Part};

#[cfg(test)]
mod tests;

const FILE: &str = "lan.sqlite";
const MAX_BYTES: usize = 400_000;
pub const MAX_SELECTION: usize = 64;
type Result<T> = std::result::Result<T, PersistenceError>;
pub type DeviceId = [u8; 32];

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Pair {
    pub peer: DeviceId,
    pub session: Uuid,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Change {
    pub key: Uuid,
    pub revision: i64,
    pub value: Option<Value>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Value {
    pub body: Body,
    pub title: Option<String>,
    pub captured_ms: i64,
}

// Keep text peers on the original v1 wire shape. Media adds a discriminator
// and binary attachments after both peers advertise media support.
impl Serialize for Value {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Wire<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            text: Option<&'a str>,
            title: &'a Option<String>,
            captured_ms: i64,
            #[serde(skip_serializing_if = "Option::is_none")]
            media: Option<&'static str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            parts: Option<&'a [Part]>,
        }
        let (text, media, parts) = match &self.body {
            Body::Text(text) => (Some(text.as_str()), None, None),
            Body::Images(parts) => (None, Some("images"), Some(parts.as_slice())),
            Body::Files(parts) => (None, Some("files"), Some(parts.as_slice())),
        };
        Wire {
            text,
            title: &self.title,
            captured_ms: self.captured_ms,
            media,
            parts,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            #[serde(default)]
            text: Option<String>,
            #[serde(default)]
            title: Option<String>,
            captured_ms: i64,
            #[serde(default)]
            media: Option<String>,
            #[serde(default)]
            parts: Vec<Part>,
        }
        let wire = Wire::deserialize(deserializer)?;
        let body = match wire.media.as_deref() {
            Some("images") if wire.text.is_none() => Body::Images(wire.parts),
            Some("files") if wire.text.is_none() => Body::Files(wire.parts),
            None => Body::Text(
                wire.text
                    .ok_or_else(|| serde::de::Error::custom("missing text"))?,
            ),
            _ => return Err(serde::de::Error::custom("invalid LAN value")),
        };
        Ok(Self {
            body,
            title: wire.title,
            captured_ms: wire.captured_ms,
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CopyRef {
    key: Uuid,
    revision: i64,
    fingerprint: [u8; 32],
}

fn eligible(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= MAX_BYTES
        && value.chars().count() <= 100_000
        && !value.contains('\0')
        && !contains_sensitive_content(value)
}

impl Value {
    fn valid(&self) -> bool {
        self.body.valid()
            && self
                .title
                .as_deref()
                .is_none_or(|s| s.len() <= 4096 && eligible(s))
            && (0..=253_402_300_799_999).contains(&self.captured_ms)
    }
}

// Opening a read-only WAL database can create read-only -wal and -shm files
// that keep sync broken even after the database permissions are repaired.
fn sidecar_available(path: &Path) -> Result<bool> {
    if !path.try_exists()? {
        return Ok(false);
    }
    let metadata = path.symlink_metadata()?;
    if !metadata.is_file() || metadata.permissions().readonly() {
        return Err(PersistenceError::ItemUnavailable);
    }
    Ok(true)
}

/// TEMP triggers can see an attached database without changing sqlite_schema
/// in the GRDB file. A store that has never enabled LAN needs no extra files.
pub fn observe(db: &Connection, database: &Path) {
    if observed(db).unwrap_or(false) {
        return;
    }
    let path = database.with_file_name(FILE);
    if !sidecar_available(&path).unwrap_or(false) {
        return;
    }
    // A damaged or unavailable sidecar must not prevent normal app startup.
    if attach(db, &path).is_err() {
        let _ = db.execute_batch("DETACH DATABASE lan");
        eprintln!("LAN change tracking is unavailable for this connection");
    }
}

fn attach(db: &Connection, path: &Path) -> Result<()> {
    let path = path.to_str().ok_or(PersistenceError::ItemUnavailable)?;
    db.execute("ATTACH DATABASE ? AS lan", [path])?;
    if db.is_readonly(c"lan")? {
        return Err(PersistenceError::ItemUnavailable);
    }
    let tx = db.unchecked_transaction()?;
    tx.prepare("SELECT peer,shared,revision,localID,pending,removed,localAuthor,detached FROM lan.lan_entry")?;
    tx.prepare("SELECT peer,session,pairedAt FROM lan.lan_peer")?;
    tx.prepare("SELECT enabled FROM lan.lan_config")?;
    tx.execute_batch(include_str!("lan/files.sql"))?;
    let version: i64 = tx.query_row("PRAGMA lan.user_version", [], |row| row.get(0))?;
    if version < 1 {
        tx.execute(
            "UPDATE main.item SET sourceApp=?
             WHERE zone='clipboard' AND sourceApp IS NULL AND sourceAppName IS NULL
               AND id IN (SELECT localID FROM lan.lan_entry
                          WHERE NOT localAuthor AND NOT detached AND NOT removed)",
            [Item::OTHER_DEVICE_SOURCE],
        )?;
    }
    if version < 2 {
        tx.execute(
            "UPDATE main.item AS item SET sourceAppName=(
                 SELECT peer.name FROM lan.lan_entry AS entry
                 JOIN lan.lan_peer AS peer ON peer.peer=entry.peer
                 WHERE entry.localID=item.id AND NOT entry.localAuthor
                   AND NOT entry.detached AND NOT entry.removed
                 ORDER BY entry.rowid LIMIT 1
             )
             WHERE item.sourceApp=? AND item.sourceAppName IS NULL
               AND EXISTS(
                   SELECT 1 FROM lan.lan_entry AS entry
                   WHERE entry.localID=item.id AND NOT entry.localAuthor
                     AND NOT entry.detached AND NOT entry.removed
               )",
            [Item::OTHER_DEVICE_SOURCE],
        )?;
        tx.execute_batch("PRAGMA lan.user_version=2")?;
    }
    tx.execute_batch(include_str!("lan/observe.sql"))?;
    tx.commit()?;
    Ok(())
}

fn observed(db: &Connection) -> Result<bool> {
    Ok(db.table_exists(Some("temp"), "lan_context")?)
}

pub(crate) fn trimming(db: &Connection, active: bool) -> Result<()> {
    if observed(db)? {
        db.execute(
            "UPDATE lan_context SET origin=?",
            [if active { "trim" } else { "local" }],
        )?;
    }
    Ok(())
}

// Only the recorder creates shares. A recapture may have reused an older UUID.
// Neither a paste-induced date change nor receiving remote data is a capture.
pub(crate) fn captured(
    db: &Connection,
    row: i64,
    capture: Capture<'_>,
    files: Option<&[Part]>,
) -> Result<()> {
    if !observed(db)? {
        return Ok(());
    }
    if !capture.allow_external_processing {
        db.execute(
            "UPDATE lan_entry SET detached=1, pending=0
             WHERE localID=(SELECT id FROM item WHERE rowID=?) AND NOT detached
               AND NOT (removed AND localAuthor)",
            [row],
        )?;
        return Ok(());
    }
    if files.is_some_and(<[Part]>::is_empty) {
        return Ok(());
    }
    let pairs = db
        .prepare_cached(
            "SELECT peer, session FROM lan_peer
         WHERE CASE WHEN pairedAt < 100000000000000 THEN pairedAt * 1000 ELSE pairedAt END <= ?
           AND (SELECT enabled FROM lan_config)",
        )?
        .query_map([capture.at.timestamp_micros()], |r| {
            Ok((r.get::<_, DeviceId>(0)?, r.get::<_, [u8; 16]>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if pairs.is_empty() {
        return Ok(());
    }
    let id: [u8; 16] = db.query_row("SELECT id FROM item WHERE rowID=?", [row], |r| r.get(0))?;
    if let Some(files) = files {
        media::save_snapshot(db, &id, files)?;
    }
    let Some(value) = read_value(db, &id)? else {
        if files.is_some() {
            db.execute("DELETE FROM lan_file WHERE localID=?", [id])?;
        }
        return Ok(());
    };
    let identity = match &value.body {
        Body::Text(text) => text.as_bytes().to_vec(),
        _ => value.body.fingerprint().to_vec(),
    };
    for (peer, session) in pairs {
        if db.execute(
            "UPDATE lan_entry SET revision=revision+1, localAuthor=1, pending=1, removed=0
            WHERE peer=? AND localID=? AND NOT detached",
            params![peer, id],
        )? != 0
        {
            continue;
        }
        // Simultaneous copies of identical text on both devices converge on
        // one key, even if the native clipboard representations differ.
        let digest = Sha256::new()
            .chain_update(session)
            .chain_update(&identity)
            .finalize();
        let mut key = [0; 16];
        key.copy_from_slice(&digest[..16]);
        // Re-copying a deleted item supersedes its tombstone. An edited or
        // pinned predecessor retains its key and cannot be overwritten.
        if db.execute(
            "UPDATE lan_entry SET revision=revision+1, localID=?, localAuthor=1, removed=0, pending=1
             WHERE peer=? AND shared=? AND removed AND NOT detached",
            params![id, peer, key],
        )? > 0 {
            continue;
        }
        if db.execute(
            "UPDATE lan_entry SET localID=?, revision=revision+1, localAuthor=1,
             pending=1, removed=0, detached=0 WHERE peer=? AND shared=? AND detached",
            params![id, peer, key],
        )? > 0
        {
            continue;
        }
        db.execute(
            "INSERT INTO lan_entry(peer,shared,localID,revision)
            VALUES (?1,CASE WHEN EXISTS(SELECT 1 FROM lan_entry WHERE peer=?1 AND shared=?2)
                         THEN randomblob(16) ELSE ?2 END,?3,1)",
            params![peer, key, id],
        )?;
    }
    Ok(())
}

fn read_value(db: &Connection, id: &[u8; 16]) -> Result<Option<Value>> {
    let row = db.query_row(
        "SELECT rowID, storage='reference' OR blobHash IS NOT NULL OR isStack, kind,
            CASE WHEN isRenamed THEN title END, CAST(round(unixepoch(createdAt,'subsec')*1000) AS INTEGER)
         FROM item i WHERE id=?1 AND zone='clipboard' AND deletedAt IS NULL AND NOT isSensitive
          AND storage IN ('copy','reference') AND NOT isPreviewOnly
          AND parentRowID IS NULL AND originalPath IS NULL
          AND NOT EXISTS (SELECT 1 FROM representation WHERE itemRowID=i.rowID AND type='public.file-url')",
        [id], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?, r.get::<_, String>(2)?,r.get(3)?,r.get::<_,Option<i64>>(4)?))
        }
    ).optional()?;
    let Some((row, is_file, kind, title, Some(captured_ms))) = row else {
        return Ok(None);
    };
    let body = match kind.as_str() {
        _ if is_file => Body::Files(media::read_files(db, row, id)?),
        "image" => Body::Images(media::read_images(db, row)?),
        "text" | "link" | "color" | "richText" => {
            let bytes: Option<Vec<u8>> = db.query_row(
                "SELECT CASE WHEN kind='color' THEN CAST(searchText AS BLOB) ELSE
                   (SELECT CASE WHEN length(data)<=?2 THEN data END FROM representation
                    WHERE itemRowID=?1 AND type='public.utf8-plain-text' ORDER BY itemIndex,position LIMIT 1) END
                 FROM item WHERE rowID=?1", params![row, MAX_BYTES as i64], |r| r.get(0))?;
            let Some(text) = bytes.and_then(|b| String::from_utf8(b).ok()) else {
                return Ok(None);
            };
            Body::Text(text)
        }
        _ => return Ok(None),
    };
    let value = Value {
        body,
        title,
        captured_ms,
    };
    Ok(value.valid().then_some(value))
}

// Resolve replay and active copy against the same snapshot. A withdrawal
// has a revision but no text. A detached or superseded version has neither.
fn current_change(
    db: &Connection,
    peer: DeviceId,
    key: Uuid,
    revision: i64,
) -> Result<Option<Change>> {
    let entry = db
        .prepare_cached(
            "SELECT localID, removed FROM lan_entry
             WHERE peer=? AND shared=? AND revision=? AND NOT detached",
        )?
        .query_row(params![peer, key.as_bytes(), revision], |row| {
            Ok((row.get(0)?, row.get::<_, bool>(1)?))
        })
        .optional()?;
    let Some((id, removed)) = entry else {
        return Ok(None);
    };
    let value = if removed { None } else { read_value(db, &id)? };
    Ok(Some(Change {
        key,
        revision,
        value,
    }))
}

pub struct Store {
    writer: DatabaseWriter,
    local: DeviceId,
}

impl Store {
    pub fn enabled(database: &Path) -> Result<bool> {
        let file = database.with_file_name(FILE);
        if !sidecar_available(&file)? {
            return Ok(false);
        }
        let db = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        Ok(db.query_row("SELECT enabled FROM lan_config", [], |r| r.get(0))?)
    }

    pub fn open(database: &Path, local: DeviceId) -> Result<Self> {
        let file = database.with_file_name(FILE);
        if file.is_symlink() {
            return Err(PersistenceError::ItemUnavailable);
        }
        crate::filesystem::pending::open_private_file(&file)?;
        let mut db = Connection::open(file)?;
        db.pragma_update(None, "foreign_keys", true)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        let tx = db.transaction()?;
        tx.execute_batch(include_str!("lan/schema.sql"))?;
        tx.execute(
            "DELETE FROM lan_peer WHERE EXISTS(SELECT 1 FROM lan_config WHERE device!=?)",
            [local],
        )?;
        tx.execute("INSERT OR REPLACE INTO lan_config VALUES (1,?,1)", [local])?;
        tx.commit()?;
        let writer = DatabaseWriter::open(database)?;
        writer
            .connection
            .execute("UPDATE lan_context SET origin='remote'", [])?;
        Ok(Self { writer, local })
    }

    pub fn disable(&self) -> Result<()> {
        self.writer
            .connection
            .execute("UPDATE lan_config SET enabled=0", [])?;
        Ok(())
    }

    pub fn pairs(&self) -> Result<Vec<Pair>> {
        let mut stmt = self
            .writer
            .connection
            .prepare("SELECT peer,session,name FROM lan_peer")?;
        Ok(stmt
            .query_map([], |row| {
                Ok(Pair {
                    peer: row.get(0)?,
                    session: Uuid::from_bytes(row.get(1)?),
                    name: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn pair(&self, pair: &Pair) -> Result<()> {
        self.pair_at(pair, Utc::now())
    }

    fn pair_at(&self, pair: &Pair, paired_at: DateTime<Utc>) -> Result<()> {
        self.writer.connection.execute(
            "INSERT OR REPLACE INTO lan_peer(peer,session,name,pairedAt) VALUES (?,?,?,?)",
            params![
                pair.peer,
                pair.session.as_bytes(),
                pair.name,
                paired_at.timestamp_micros()
            ],
        )?;
        Ok(())
    }

    pub fn unpair(&self, peer: DeviceId) -> Result<()> {
        self.writer
            .connection
            .execute("DELETE FROM lan_peer WHERE peer=?", [peer])?;
        Ok(())
    }

    pub fn pending(&self, peer: DeviceId) -> Result<Vec<Change>> {
        self.pending_for(peer, true)
    }

    pub fn pending_for(&self, peer: DeviceId, media: bool) -> Result<Vec<Change>> {
        let tx = self.writer.connection.unchecked_transaction()?;
        let mut pending = Vec::new();
        let mut size = 0;
        let rows = tx
            .prepare_cached(
                "SELECT shared,revision FROM lan_entry
                 WHERE peer=? AND pending=1 AND NOT detached
                   AND (? OR removed OR EXISTS (SELECT 1 FROM item WHERE id=localID AND storage='copy'
                       AND blobHash IS NULL AND NOT isStack AND kind IN ('text','color','richText','link')))
                 ORDER BY rowid LIMIT 32",
            )?
            .query_map(params![peer, media], |r| Ok((Uuid::from_bytes(r.get(0)?), r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (key, revision) in rows {
            let Some(change) = current_change(&tx, peer, key, revision)? else {
                continue;
            };
            if let Some(value) = &change.value {
                match &value.body {
                    Body::Text(text) => size += text.len(),
                    // Limit each turn to one media payload, even with many small files.
                    _ => size = MAX_BYTES,
                }
            }
            pending.push(change);
            if size >= MAX_BYTES {
                break;
            }
        }
        tx.commit()?;
        Ok(pending)
    }

    fn require_authorized(db: &Connection, pair: &Pair) -> Result<()> {
        let authorized: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM lan_peer WHERE peer=? AND session=?) AND (SELECT enabled FROM lan_config)",
            params![pair.peer, pair.session.as_bytes()],
            |r| r.get(0),
        )?;
        if !authorized {
            return Err(PersistenceError::ItemUnavailable);
        }
        Ok(())
    }

    /// A receipt is valid only for the grant and revision that sent the batch.
    pub fn acknowledge(&self, pair: &Pair, sent: &[Change]) -> Result<()> {
        if sent.is_empty() {
            return Ok(());
        }
        let tx = self.writer.transaction()?;
        Self::require_authorized(&tx, pair)?;
        for change in sent {
            tx.execute(
                "UPDATE lan_entry SET pending=0, removed=?
                 WHERE peer=? AND shared=? AND revision=? AND localAuthor=1 AND pending=1 AND NOT detached",
                params![
                    change.value.is_none(),
                    pair.peer,
                    change.key.as_bytes(),
                    change.revision
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn receive(&self, pair: &Pair, changes: &[Change]) -> Result<()> {
        let has_files = changes
            .iter()
            .any(|change| matches!(change.value.as_ref().map(|v| &v.body), Some(Body::Files(_))));
        let _guard = has_files
            .then(|| self.writer.file_operation_guard())
            .transpose()?;
        // A packet with no history changes can still carry an active copy.
        let tx = if changes.is_empty() {
            self.writer.connection.unchecked_transaction()?
        } else {
            self.writer.transaction()?
        };
        Self::require_authorized(&tx, pair)?;
        if changes.len() > 32 {
            return Err(PersistenceError::ItemUnavailable);
        }
        let mut batch = content::Batch::new(self.writer.root());
        for change in changes {
            self.merge(&tx, pair.peer, &pair.name, change, &mut batch)?;
        }
        tx.commit()?;
        batch.finish();
        Ok(())
    }

    fn merge(
        &self,
        db: &Connection,
        peer: DeviceId,
        name: &str,
        change: &Change,
        batch: &mut content::Batch<'_>,
    ) -> Result<()> {
        if !(1..=i64::MAX / 2).contains(&change.revision)
            || change.value.as_ref().is_some_and(|value| !value.valid())
        {
            return Err(PersistenceError::ItemUnavailable);
        }
        let key = change.key.as_bytes();
        let prior = db.query_row(
            "SELECT localID,revision,removed,localAuthor,detached FROM lan_entry WHERE peer=? AND shared=?",
            params![peer,key], |r| {
                Ok((r.get::<_,[u8;16]>(0)?,r.get::<_,i64>(1)?,r.get::<_,bool>(2)?,
                    r.get::<_,bool>(3)?,r.get::<_,bool>(4)?))
            },
        ).optional()?;
        let removed = change.value.is_none();
        let mut local_id = if let Some((id, version, deleted, ours, detached)) = prior {
            let author = if ours { self.local } else { peer };
            if detached || (change.revision, removed, peer) <= (version, deleted, author) {
                return Ok(());
            }
            id
        } else {
            // A wire key is never used as a local database ID.
            Uuid::new_v4().into_bytes()
        };
        let mut existing = db
            .query_row(
                "SELECT rowID,zone='clipboard' AND NOT isSensitive AND parentRowID IS NULL
            AND storage IN ('copy','reference') AND originalPath IS NULL
            FROM item WHERE id=?",
                [local_id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?)),
            )
            .optional()?;
        if matches!(existing, Some((_, false))) {
            return Ok(());
        }
        let mut preserve_other_peer_pending = false;
        if let Some(value) = &change.value {
            let shared_with_another_peer = if existing.is_some() {
                db.query_row(
                    "SELECT EXISTS(
                        SELECT 1 FROM lan_entry
                        WHERE localID=? AND peer!=? AND NOT detached AND NOT removed
                    )",
                    params![local_id, peer],
                    |row| row.get::<_, bool>(0),
                )?
            } else {
                false
            };
            if shared_with_another_peer {
                local_id = Uuid::new_v4().into_bytes();
                existing = None;
                preserve_other_peer_pending = true;
            }
            write_value(db, local_id, existing.map(|v| v.0), value, name, batch)?;
            db.execute(
                "UPDATE item SET sourceApp=?,sourceAppName=? WHERE id=?",
                params![Item::OTHER_DEVICE_SOURCE, name, local_id],
            )?;
        } else if existing.is_some() {
            let shared_with_another_peer: bool = db.query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM lan_entry
                    WHERE localID=? AND peer!=? AND NOT detached AND NOT removed
                )",
                params![local_id, peer],
                |row| row.get(0),
            )?;
            preserve_other_peer_pending = shared_with_another_peer;
            if !shared_with_another_peer {
                db.execute("DELETE FROM item WHERE id=?", [local_id])?;
            }
        }
        // A remote rewrite must not reach another peer. Its pending withdrawal
        // carries no text and still needs that peer's own acknowledgement.
        if !preserve_other_peer_pending {
            db.execute(
                "UPDATE lan_entry SET pending=0 WHERE localID=? AND peer!=? AND NOT removed",
                params![local_id, peer],
            )?;
        }
        db.execute(
            "INSERT INTO lan_entry(peer,shared,localID,revision,removed,localAuthor,pending)
            VALUES (?,?,?,?,?,0,0) ON CONFLICT(peer,shared) DO UPDATE SET
            localID=excluded.localID,revision=excluded.revision,removed=excluded.removed,localAuthor=0,pending=0",
            params![peer, key, local_id, change.revision, removed],
        )?;
        Ok(())
    }

    pub fn copy_refs(&self, peer: DeviceId, ids: &[Uuid]) -> Result<Option<Vec<CopyRef>>> {
        if ids.is_empty() || ids.len() > MAX_SELECTION {
            return Ok(None);
        }
        let db = self.writer.connection.unchecked_transaction()?;
        let mut refs = Vec::new();
        for id in ids {
            let item = db
                .query_row(
                    "SELECT shared,revision FROM lan_entry
                 WHERE peer=? AND localID=? AND NOT detached AND NOT removed",
                    params![peer, id.as_bytes()],
                    |r| Ok((Uuid::from_bytes(r.get(0)?), r.get(1)?)),
                )
                .optional()?;
            let Some((key, revision)) = item else {
                return Ok(None);
            };
            let Some(value) = current_change(&db, peer, key, revision)?.and_then(|c| c.value)
            else {
                return Ok(None);
            };
            refs.push(CopyRef {
                key,
                revision,
                fingerprint: value.body.fingerprint(),
            });
        }
        Ok(Some(refs))
    }

    pub fn copy_text(&self, peer: DeviceId, refs: &[CopyRef]) -> Result<Option<String>> {
        Ok(match self.copy_body(peer, refs)? {
            Some(Body::Text(text)) => Some(text),
            _ => None,
        })
    }

    pub fn copy_body(&self, peer: DeviceId, refs: &[CopyRef]) -> Result<Option<Body>> {
        if refs.is_empty() || refs.len() > MAX_SELECTION {
            return Ok(None);
        }
        let tx = self.writer.connection.unchecked_transaction()?;
        let mut body: Option<Body> = None;
        for item in refs {
            let change = current_change(&tx, peer, item.key, item.revision)?;
            let Some(value) = change.and_then(|c| c.value) else {
                return Ok(None);
            };
            if value.body.fingerprint() != item.fingerprint {
                return Ok(None);
            }
            if let Some(joined) = &mut body {
                if !joined.append(value.body) {
                    return Ok(None);
                }
            } else {
                body = Some(value.body);
            }
        }
        Ok(body)
    }
}

fn write_value(
    db: &Connection,
    id: [u8; 16],
    row: Option<i64>,
    value: &Value,
    name: &str,
    batch: &mut content::Batch<'_>,
) -> Result<()> {
    let at = DateTime::from_timestamp_millis(value.captured_ms)
        .ok_or(PersistenceError::ItemUnavailable)?;
    let capture = Capture {
        id: Uuid::from_bytes(id),
        at,
        source_app: Some(Item::OTHER_DEVICE_SOURCE),
        source_app_name: Some(name),
        pending: false,
        allow_external_processing: true,
    };
    if let Some(row) = row {
        let (file, image): (bool, bool) = db.query_row(
            "SELECT storage='reference' OR blobHash IS NOT NULL OR isStack, kind='image' FROM item WHERE rowID=?",
            [row], |r| Ok((r.get(0)?,r.get(1)?)))?;
        if file != matches!(value.body, Body::Files(_))
            || (!file && image != matches!(value.body, Body::Images(_)))
        {
            return Err(PersistenceError::ItemUnavailable);
        }
    }
    let Body::Text(text) = &value.body else {
        return media::write(db, capture, row, value, batch);
    };
    let formats = [Representation::plain_text(text)];
    let entry = Entry::new(&formats).ok_or(PersistenceError::ItemUnavailable)?;
    let row = if let Some(row) = row {
        // Preserve rich formats on a rename, recapture or unchanged conflict winner.
        let same: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM representation WHERE itemRowID=? AND type='public.utf8-plain-text' AND data=?)",
            params![row,text.as_bytes()],|r|r.get(0),
        )?;
        if !same {
            db.execute("DELETE FROM representation WHERE itemRowID=?", [row])?;
            db.execute(
                "INSERT INTO representation(itemRowID,itemIndex,position,type,data) VALUES (?,0,0,'public.utf8-plain-text',?)",
                params![row,text.as_bytes()],
            )?;
            db.execute(
                "UPDATE item SET kind=?,searchText=?,contentHash=?,linkFetchedAt=NULL WHERE rowID=?",
                params![entry.kind,entry.search,entry.hash,row],
            )?;
        }
        row
    } else {
        entry.insert(db, Zone::Clipboard, capture)?
    };
    db.execute(
        "UPDATE item SET title=?,isRenamed=?,createdAt=?,deletedAt=NULL WHERE rowID=?",
        params![
            value.title.as_ref().unwrap_or(&entry.title),
            value.title.is_some(),
            crate::writer::timestamp(at),
            row
        ],
    )?;
    Ok(())
}
