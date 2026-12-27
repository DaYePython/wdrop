use super::{Capture, Entry, MAX_SELECTION, Result, Store, Value, eligible, observed};
use crate::{
    DatabaseWriter, PersistenceError, Representation, content, filesystem::read_regular_file,
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use wdrop_domain::{StorageMode, Zone, contains_sensitive_content};

pub const MAX_MEDIA_BYTES: usize = 20 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Body {
    Text(String),
    Images(Vec<Part>),
    Files(Vec<Part>),
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Part {
    // An image type identifier or a file basename. The encrypted stream
    // carries bytes separately from JSON, in the same order as this list.
    pub name: String,
    #[serde(skip)]
    pub data: Vec<u8>,
}

impl Body {
    pub fn parts(&self) -> &[Part] {
        match self {
            Self::Text(_) => &[],
            Self::Images(parts) | Self::Files(parts) => parts,
        }
    }

    pub fn parts_mut(&mut self) -> &mut [Part] {
        match self {
            Self::Text(_) => &mut [],
            Self::Images(parts) | Self::Files(parts) => parts,
        }
    }

    pub(super) fn valid(&self) -> bool {
        if let Self::Text(text) = self {
            return eligible(text);
        }
        let parts = self.parts();
        (1..=MAX_SELECTION).contains(&parts.len())
            && parts.iter().map(|p| p.data.len()).sum::<usize>() <= MAX_MEDIA_BYTES
            && parts.iter().all(|part| match self {
                Self::Images(_) => image_type(&part.name) && !part.data.is_empty(),
                Self::Files(_) => {
                    safe_name(&part.name)
                        && !std::str::from_utf8(&part.data).is_ok_and(contains_sensitive_content)
                }
                Self::Text(_) => unreachable!(),
            })
    }

    pub fn fingerprint(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        match self {
            Self::Text(text) => return Sha256::digest(text.as_bytes()).into(),
            Self::Images(_) => hash.update(b"images"),
            Self::Files(_) => hash.update(b"files"),
        }
        for part in self.parts() {
            hash.update((part.name.len() as u64).to_be_bytes());
            hash.update(part.name.as_bytes());
            hash.update((part.data.len() as u64).to_be_bytes());
            hash.update(&part.data);
        }
        hash.finalize().into()
    }

    /// Called on the background export worker before the local clipboard write.
    pub fn export_fingerprint(formats: &[Representation], files: bool) -> Option<[u8; 32]> {
        let body = if files {
            let paths = formats
                .iter()
                .map(|format| {
                    if format.type_id != "public.file-url" {
                        return None;
                    }
                    let url = url::Url::parse(std::str::from_utf8(&format.data).ok()?).ok()?;
                    url.to_file_path().ok()
                })
                .collect::<Option<Vec<_>>>()?;
            Self::Files(load_files(&paths)?)
        } else {
            Self::Images(select_images(formats))
        };
        body.valid().then(|| body.fingerprint())
    }

    pub(super) fn append(&mut self, next: Self) -> bool {
        match (self, next) {
            (Self::Text(text), Self::Text(other)) => {
                text.push('\n');
                text.push_str(&other);
            }
            (Self::Images(parts), Self::Images(other))
            | (Self::Files(parts), Self::Files(other)) => {
                parts.extend(other);
                if parts.len() > MAX_SELECTION
                    || parts.iter().map(|p| p.data.len()).sum::<usize>() > MAX_MEDIA_BYTES
                {
                    return false;
                }
            }
            _ => return false,
        }
        true
    }
}

// Validate on both platforms, including separators and device names which
// are legal on macOS but would address something else on Windows.
pub(super) fn safe_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    name.len() <= 255
        && eligible(name)
        && !name.ends_with(['.', ' '])
        && !name
            .chars()
            .any(|c| c.is_control() || r#"/\:*?"<>|"#.contains(c))
        && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !matches!(
            stem.as_bytes(),
            [b'C', b'O', b'M', b'0'..=b'9'] | [b'L', b'P', b'T', b'0'..=b'9']
        )
}

fn image_type(name: &str) -> bool {
    matches!(
        name,
        "public.png"
            | "public.jpeg"
            | "public.tiff"
            | "com.microsoft.bmp"
            | "com.compuserve.gif"
            | "org.webmproject.webp"
            | "public.webp"
    )
}

// A pasteboard item can contain several encodings of the same image, as
// well as source-app metadata. Keep one portable image per pasteboard item.
fn select_images(formats: &[Representation]) -> Vec<Part> {
    formats
        .chunk_by(|a, b| a.item_index == b.item_index)
        .filter_map(|group| {
            let image = group
                .iter()
                .filter(|f| image_type(&f.type_id) && !f.data.is_empty())
                .min_by_key(|f| f.type_id != "public.png")?;
            Some(Part {
                name: image.type_id.clone(),
                data: image.data.clone(),
            })
        })
        .collect()
}

pub(super) fn read_images(db: &Connection, row: i64) -> Result<Vec<Part>> {
    let mut query = db.prepare_cached(
        "SELECT itemIndex,type,data FROM (
            SELECT itemIndex,type,data,ROW_NUMBER() OVER (
                PARTITION BY itemIndex ORDER BY (type='public.png') DESC,position
            ) AS preference
            FROM representation WHERE itemRowID=? AND type IN (
                'public.png','public.jpeg','public.tiff','com.microsoft.bmp',
                'com.compuserve.gif','org.webmproject.webp','public.webp'
            )
         ) WHERE preference=1 ORDER BY itemIndex",
    )?;
    let mut rows = query.query([row])?;
    let mut formats = Vec::new();
    let mut remaining = MAX_MEDIA_BYTES;
    while let Some(row) = rows.next()? {
        let type_id: String = row.get(1)?;
        let data = row
            .get_ref(2)?
            .as_blob()
            .map_err(|_| PersistenceError::ItemUnavailable)?;
        if data.len() > remaining {
            return Ok(Vec::new());
        }
        remaining -= data.len();
        let item_index = usize::try_from(row.get::<_, i64>(0)?)
            .map_err(|_| PersistenceError::ItemUnavailable)?;
        formats.push(Representation {
            item_index,
            type_id,
            data: data.to_vec(),
        });
    }
    Ok(select_images(&formats))
}

fn load_files(paths: &[PathBuf]) -> Option<Vec<Part>> {
    if !(1..=MAX_SELECTION).contains(&paths.len()) {
        return None;
    }
    let mut remaining = MAX_MEDIA_BYTES;
    let mut parts = Vec::with_capacity(paths.len());
    for path in paths {
        let name = path.file_name()?.to_str()?;
        if !safe_name(name) {
            return None;
        }
        let data = read_regular_file(path, remaining)?;
        remaining -= data.len();
        parts.push(Part {
            name: name.to_owned(),
            data,
        });
    }
    Some(parts)
}

// File I/O precedes the SQLite writer lock. Recheck each pair inside captured().
pub(crate) fn snapshot_files(
    writer: &DatabaseWriter,
    paths: &[PathBuf],
    capture: Capture<'_>,
) -> Result<Option<Vec<Part>>> {
    let db = &writer.connection;
    super::observe(db, &writer.database_path());
    if !capture.allow_external_processing || !observed(db)? {
        return Ok(None);
    }
    let sharing: bool = db.query_row(
        "SELECT enabled AND EXISTS(SELECT 1 FROM lan_peer WHERE
         CASE WHEN pairedAt < 100000000000000 THEN pairedAt * 1000 ELSE pairedAt END <= ?)
         FROM lan_config",
        [capture.at.timestamp_micros()],
        |row| row.get(0),
    )?;
    Ok(sharing.then(|| load_files(paths).unwrap_or_default()))
}

pub(super) fn save_snapshot(db: &Connection, id: &[u8; 16], files: &[Part]) -> Result<()> {
    db.execute("DELETE FROM lan_file WHERE localID=?", [id])?;
    let mut insert =
        db.prepare_cached("INSERT INTO lan_file(localID,position,name,data) VALUES(?,?,?,?)")?;
    for (index, file) in files.iter().enumerate() {
        insert.execute(params![id, index as i64, file.name, file.data])?;
    }
    Ok(())
}

pub(super) fn read_files(db: &Connection, row: i64, id: &[u8; 16]) -> Result<Vec<Part>> {
    let mut files = db.prepare_cached(
        "SELECT f.storage,f.lastKnownPath,f.blobHash,f.isSensitive OR f.deletedAt IS NOT NULL OR f.zone!='clipboard'
         FROM item i JOIN item f ON (i.isStack AND f.parentRowID=i.rowID) OR (NOT i.isStack AND f.rowID=i.rowID)
         WHERE i.rowID=? ORDER BY f.rowID")?;
    let mut rows = files.query([row])?;
    let mut parts = Vec::new();
    let mut remaining = MAX_MEDIA_BYTES;
    while let Some(file) = rows.next()? {
        if file.get::<_, bool>(3)? || parts.len() >= MAX_SELECTION {
            return Ok(vec![]);
        }
        let Some(path) = file.get::<_, Option<String>>(1)? else {
            return Ok(vec![]);
        };
        let Some(name) = Path::new(&path).file_name().and_then(|s| s.to_str()) else {
            return Ok(vec![]);
        };
        let data = match file.get::<_, String>(0)?.as_str() {
            "reference" => {
                use rusqlite::OptionalExtension;
                db.query_row("SELECT data FROM lan_file WHERE localID=? AND position=? AND name=? AND length(data)<=?",
                    params![id, parts.len() as i64, name, remaining as i64], |r| r.get(0)).optional()?
            }
            "copy" => {
                let root = db
                    .path()
                    .and_then(|p| Path::new(p).parent())
                    .ok_or(PersistenceError::ItemUnavailable)?;
                let hash: String = file.get(2)?;
                read_regular_file(&content::blob_path(root, &hash)?, remaining)
            }
            _ => None,
        };
        let Some(data) = data else { return Ok(vec![]) };
        remaining -= data.len();
        parts.push(Part {
            name: name.to_owned(),
            data,
        });
    }
    Ok(parts)
}

fn image_formats(parts: &[Part]) -> Vec<Representation> {
    parts
        .iter()
        .enumerate()
        .map(|(item_index, part)| Representation {
            item_index,
            type_id: part.name.clone(),
            data: part.data.clone(),
        })
        .collect()
}

pub(super) fn write(
    db: &Connection,
    capture: Capture<'_>,
    mut row: Option<i64>,
    value: &Value,
    batch: &mut content::Batch<'_>,
) -> Result<()> {
    if let Some(existing) = row {
        // A rename or conflict winner should retain local encodings, external
        // references and member IDs. Only a changed payload needs new storage.
        let unchanged = super::read_value(db, capture.id.as_bytes())?
            .is_some_and(|current| current.body == value.body);
        if !unchanged {
            db.execute("DELETE FROM item WHERE rowID=?", [existing])?;
            row = None;
        }
    }
    let default_title = match &value.body {
        Body::Images(images) => {
            if row.is_none() {
                let formats = image_formats(images);
                let entry = Entry::new(&formats)
                    .filter(|e| e.kind == "image")
                    .ok_or(PersistenceError::ItemUnavailable)?;
                entry.insert(db, Zone::Clipboard, capture)?;
            }
            String::new()
        }
        Body::Files(files) => {
            if row.is_none() {
                let prepared = files
                    .iter()
                    .map(|part| batch.install_bytes(&part.name, &part.data))
                    .collect::<Result<Vec<_>>>()?;
                crate::files::insert_prepared(
                    db,
                    &prepared,
                    Zone::Clipboard,
                    StorageMode::Copy,
                    capture,
                    &[],
                    None,
                )?;
            }
            files
                .iter()
                .map(|part| part.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        }
        Body::Text(_) => unreachable!(),
    };
    db.execute(
        "UPDATE item SET title=?,isRenamed=?,createdAt=?,deletedAt=NULL WHERE id=?",
        params![
            value.title.as_ref().unwrap_or(&default_title),
            value.title.is_some(),
            crate::writer::timestamp(capture.at),
            capture.id.as_bytes()
        ],
    )?;
    Ok(())
}

impl Store {
    pub fn copy_formats(
        &self,
        peer: super::DeviceId,
        refs: &[super::CopyRef],
    ) -> Result<Option<Vec<Representation>>> {
        let Some(body) = self.copy_body(peer, refs)? else {
            return Ok(None);
        };
        let formats = match body {
            Body::Text(text) => vec![Representation::plain_text(&text)],
            Body::Images(images) => image_formats(&images),
            Body::Files(files) => {
                let _guard = self.writer.file_operation_guard()?;
                let outbox = self.writer.root().join("outbox");
                let mut exports = Vec::new();
                let mut formats = Vec::new();
                for (item_index, file) in files.into_iter().enumerate() {
                    let (dir, path) = crate::files::export_destination(&outbox, &file.name)?;
                    std::fs::write(&path, file.data)?;
                    let url = url::Url::from_file_path(path)
                        .map_err(|_| PersistenceError::ItemUnavailable)?;
                    formats.push(Representation {
                        item_index,
                        type_id: "public.file-url".into(),
                        data: url.as_str().as_bytes().to_vec(),
                    });
                    exports.push(dir);
                }
                for directory in exports {
                    let _ = directory.keep();
                }
                formats
            }
        };
        Ok(Some(formats))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lan::Value;

    #[test]
    fn text_wire_value_remains_v1_compatible_and_media_has_bounded_parts() {
        let value = Value {
            body: Body::Text("hello".into()),
            title: None,
            captured_ms: 1,
        };
        let json = serde_json::to_string(&value).unwrap();
        assert_eq!(json, r#"{"text":"hello","title":null,"captured_ms":1}"#);
        assert_eq!(serde_json::from_str::<Value>(&json).unwrap(), value);
        let old_peer = r#"{"text":"hello","title":null,"captured_ms":1}"#;
        assert_eq!(serde_json::from_str::<Value>(old_peer).unwrap(), value);

        let image = Value {
            body: Body::Images(vec![Part {
                name: "public.png".into(),
                data: vec![1, 2],
            }]),
            title: None,
            captured_ms: 1,
        };
        let json = serde_json::to_string(&image).unwrap();
        assert!(json.contains(r#""media":"images""#));
        let decoded: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.body.parts()[0].name, "public.png");
        assert!(decoded.body.parts()[0].data.is_empty());

        for name in ["../x", "CON.txt", "a\\b", "file.", "a\0b"] {
            assert!(!safe_name(name), "accepted {name:?}");
        }
    }
}
