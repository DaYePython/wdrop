//! Version 1 of ClipboardPendingStore in ClipboardSaveQueue.swift.
use super::store::{Format, Manifest, invalid};
use crate::{PersistenceError, Representation, files::CapturedFile, representations::Entry};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use wdrop_domain::{ItemKind, StorageMode, Zone};

#[derive(Deserialize)]
pub(super) struct SwiftManifest {
    version: u16,
    order: u64,
    item: SwiftItem,
    files: Vec<SwiftItem>,
    formats: Vec<SwiftFormat>,
    #[serde(rename = "bytes")]
    _bytes: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SwiftItem {
    id: Uuid,
    zone: Zone,
    storage: StorageMode,
    created_at: f64,
    is_sensitive: bool,
    is_stack: bool,
    kind: ItemKind,
    title: String,
    search_text: String,
    is_preview_only: bool,
    content_hash: Option<String>,
    bookmark: Option<String>,
    last_known_path: Option<String>,
    source_app: Option<String>,
    source_app_name: Option<String>,
}

// Both Swift and Rust persist the classification from before the size limit
// and fingerprint the actual bytes that will be replayed.
#[derive(Clone, Deserialize, Serialize)]
pub(super) struct CapturedContent {
    #[serde(deserialize_with = "deserialize_kind")]
    kind: String,
    title: String,
    search: String,
    sensitive: bool,
    preview_only: bool,
    hash: Option<String>,
}

fn clipboard_kind(kind: ItemKind) -> Result<&'static str, PersistenceError> {
    match kind {
        ItemKind::Text => Ok("text"),
        ItemKind::RichText => Ok("richText"),
        ItemKind::Link => Ok("link"),
        ItemKind::Color => Ok("color"),
        ItemKind::Image => Ok("image"),
        _ => Err(invalid("invalid Clipboard content type")),
    }
}

fn deserialize_kind<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    clipboard_kind(ItemKind::deserialize(deserializer)?)
        .map(str::to_owned)
        .map_err(serde::de::Error::custom)
}

impl CapturedContent {
    pub fn take(entry: Entry<'_>) -> (Self, Vec<Representation>) {
        let content = Self {
            kind: entry.kind,
            title: entry.title,
            search: entry.search,
            sensitive: entry.sensitive,
            preview_only: entry.preview_only,
            hash: Some(entry.hash),
        };
        (
            content,
            entry
                .formats
                .into_iter()
                .map(std::borrow::Cow::into_owned)
                .collect(),
        )
    }

    pub fn sensitive(&self) -> bool {
        self.sensitive
    }

    pub fn entry(self, formats: &[Representation]) -> Result<Entry<'_>, PersistenceError> {
        let entry = Entry::from_snapshot(
            formats.iter().map(std::borrow::Cow::Borrowed).collect(),
            self.kind,
            self.title,
            self.search,
            self.sensitive,
            self.preview_only,
        );
        if self.hash.is_some_and(|hash| hash != entry.hash) {
            return Err(invalid(
                "Clipboard formats do not match the captured fingerprint",
            ));
        }
        Ok(entry)
    }
}

#[derive(Deserialize)]
struct SwiftFormat {
    #[serde(rename = "itemIndex")]
    item_index: usize,
    #[serde(rename = "type")]
    type_id: String,
}

impl SwiftItem {
    fn reference(&self) -> Result<(Vec<u8>, CapturedFile), PersistenceError> {
        if self.zone != Zone::Clipboard || self.storage != StorageMode::Reference || self.is_stack {
            return Err(invalid("expected a Clipboard file reference"));
        }
        let path = self
            .last_known_path
            .as_ref()
            .map(|s| s.as_bytes().to_vec())
            .ok_or_else(|| invalid("missing Clipboard file path"))?;
        let bookmark = self
            .bookmark
            .as_deref()
            .map(|value| STANDARD.decode(value))
            .transpose()
            .map_err(|_| invalid("invalid Swift file bookmark"))?;
        Ok((
            path,
            CapturedFile {
                id: self.id,
                bookmark,
            },
        ))
    }
}

impl SwiftManifest {
    pub fn into_manifest(self) -> Result<Manifest, PersistenceError> {
        let item = self.item;
        if self.version != 1 || item.zone != Zone::Clipboard {
            return Err(invalid("invalid Swift Clipboard manifest"));
        }
        // JSONEncoder encodes Date as seconds since 2001-01-01, including fractions.
        const REFERENCE_DATE: i64 = 978_307_200;
        let seconds = item.created_at.floor();
        let captured_at = (seconds as i64)
            .checked_add(REFERENCE_DATE)
            .and_then(|s| {
                DateTime::<Utc>::from_timestamp(
                    s,
                    ((item.created_at - seconds) * 1e9).round() as u32,
                )
            })
            .ok_or_else(|| invalid("capture date out of range"))?;
        let mut file_paths = Vec::new();
        let mut files = Vec::new();
        let content = match item.storage {
            StorageMode::Copy
                if !item.is_stack && self.files.is_empty() && !self.formats.is_empty() =>
            {
                Some(CapturedContent {
                    kind: clipboard_kind(item.kind)?.into(),
                    title: item.title,
                    search: item.search_text,
                    sensitive: item.is_sensitive,
                    preview_only: item.is_preview_only,
                    hash: item.content_hash,
                })
            }
            // ClipboardEntry sets the stack flag only when the members reach SQLite.
            StorageMode::Reference if self.formats.is_empty() => {
                let members = if self.files.is_empty() {
                    std::slice::from_ref(&item)
                } else {
                    &self.files
                };
                for member in members {
                    let (path, file) = member.reference()?;
                    file_paths.push(path);
                    files.push(file);
                }
                None
            }
            _ => return Err(invalid("invalid Swift Clipboard storage")),
        };
        Ok(Manifest {
            version: self.version,
            capture_id: item.id,
            order: self.order,
            captured_at,
            sensitive: Some(item.is_sensitive),
            content,
            files,
            file_paths,
            file_path_encoding: None,
            source_app: item.source_app,
            source_app_name: item.source_app_name,
            allow_external_processing: true,
            formats: self
                .formats
                .into_iter()
                .map(|f| Format {
                    item_index: f.item_index,
                    type_id: f.type_id,
                    byte_length: None,
                })
                .collect(),
        })
    }
}
