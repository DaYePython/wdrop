use serde::{Deserialize, Serialize};
use std::path::Path;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Zone {
    Clipboard,
    Shelf,
    Library,
}

impl Zone {
    pub const fn as_db_value(self) -> &'static str {
        match self {
            Self::Clipboard => "clipboard",
            Self::Shelf => "shelf",
            Self::Library => "library",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StorageMode {
    Reference,
    Copy,
    Moved,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ItemKind {
    Image,
    Video,
    Audio,
    Pdf,
    Document,
    Spreadsheet,
    Presentation,
    Code,
    Archive,
    Installer,
    App,
    Folder,
    Text,
    #[serde(rename = "richText")]
    RichText,
    Link,
    Color,
    File,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CategorySource {
    Jev,
    Manual,
    Agent,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ReferenceHealth {
    Ok,
    Relocated,
    Unavailable,
    Missing,
}

/// Persisted item data. Field names and enum values follow the released Swift SQLite schema.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub row_id: Option<i64>,
    pub id: Uuid,
    pub zone: Zone,
    pub storage: StorageMode,
    pub kind: ItemKind,
    pub title: String,
    pub search_text: String,
    pub category: Option<String>,
    pub category_source: Option<CategorySource>,
    pub category_confidence: Option<f64>,
    pub category_model: Option<String>,
    pub bookmark: Option<Vec<u8>>,
    pub last_known_path: Option<String>,
    pub blob_hash: Option<String>,
    pub byte_size: Option<i64>,
    pub original_path: Option<String>,
    pub parent_row_id: Option<i64>,
    pub source_app: Option<String>,
    pub source_app_name: Option<String>,
    pub source_url: Option<String>,
    pub health: Option<ReferenceHealth>,
    pub is_sensitive: bool,
    pub sensitivity_override: Option<bool>,
    pub content_hash: Option<String>,
    pub is_preview_only: bool,
    pub is_stack: bool,
    pub extracted_at: Option<f64>,
    pub recognized_text: Option<String>,
    pub recognized_at: Option<f64>,
    pub classified_at: Option<f64>,
    pub category_suggestion: Option<String>,
    pub classification_request: Option<String>,
    pub classification_forces_request: bool,
    pub link_fetched_at: Option<f64>,
    pub is_renamed: bool,
    pub created_at: f64,
    pub added_at: Option<f64>,
    pub last_used_at: f64,
    pub use_count: i64,
    pub expires_at: Option<f64>,
    pub deleted_at: Option<f64>,
    pub sync_version: i64,
}

pub fn item_excerpt(search_text: &str, is_file: bool) -> Option<&str> {
    let text = if is_file {
        search_text.trim_start_matches('\n').split_once('\n')?.1
    } else {
        search_text
    };
    (!text.is_empty()).then_some(text)
}

impl Item {
    pub const OTHER_DEVICE_SOURCE: &'static str = "com.apple.is-remote-clipboard";

    pub fn is_file(&self) -> bool {
        self.storage != StorageMode::Copy || self.blob_hash.is_some() || self.is_stack
    }

    pub fn is_content_editable(&self) -> bool {
        self.zone != Zone::Shelf
            && self.deleted_at.is_none()
            && !self.is_file()
            && !self.is_preview_only
            && matches!(
                self.kind,
                ItemKind::Text | ItemKind::RichText | ItemKind::Link | ItemKind::Color
            )
    }

    /// Preserves the original extension when a renamed file omits it.
    pub fn export_name(&self) -> String {
        let Some(original_path) = self
            .original_path
            .as_deref()
            .or(self.last_known_path.as_deref())
        else {
            return self.title.clone();
        };
        if !self.is_renamed {
            return self.title.clone();
        }

        let original_extension = Path::new(original_path)
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default();
        if original_extension.is_empty() {
            return self.title.clone();
        }

        let title_extension = Path::new(&self.title)
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default();
        if title_extension.eq_ignore_ascii_case(original_extension) {
            return self.title.clone();
        }

        format!("{}.{}", self.title, original_extension)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_item() -> Item {
        Item {
            row_id: None,
            id: Uuid::nil(),
            zone: Zone::Library,
            storage: StorageMode::Copy,
            kind: ItemKind::Text,
            title: "note".into(),
            search_text: "text".into(),
            category: None,
            category_source: None,
            category_confidence: None,
            category_model: None,
            bookmark: None,
            last_known_path: None,
            blob_hash: None,
            byte_size: None,
            original_path: None,
            parent_row_id: None,
            source_app: None,
            source_app_name: None,
            source_url: None,
            health: None,
            is_sensitive: false,
            sensitivity_override: None,
            content_hash: None,
            is_preview_only: false,
            is_stack: false,
            extracted_at: None,
            recognized_text: None,
            recognized_at: None,
            classified_at: None,
            category_suggestion: None,
            classification_request: None,
            classification_forces_request: false,
            link_fetched_at: None,
            is_renamed: false,
            created_at: 0.0,
            added_at: None,
            last_used_at: 0.0,
            use_count: 0,
            expires_at: None,
            deleted_at: None,
            sync_version: 0,
        }
    }

    #[test]
    fn text_content_is_editable_when_it_is_in_the_library() {
        assert!(text_item().is_content_editable());
    }

    #[test]
    fn shelf_content_is_not_editable() {
        let mut item = text_item();
        item.zone = Zone::Shelf;
        assert!(!item.is_content_editable());
    }

    #[test]
    fn renamed_file_keeps_its_original_extension() {
        let mut item = text_item();
        item.title = "renamed".into();
        item.last_known_path = Some("/tmp/archive.tar.gz".into());
        item.is_renamed = true;
        assert_eq!(item.export_name(), "renamed.gz");
    }

    #[test]
    fn existing_extension_is_not_duplicated() {
        let mut item = text_item();
        item.title = "renamed.GZ".into();
        item.last_known_path = Some("/tmp/archive.tar.gz".into());
        item.is_renamed = true;
        assert_eq!(item.export_name(), "renamed.GZ");
    }
}
