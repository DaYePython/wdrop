use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Representation {
    pub item_index: usize,
    pub type_id: String,
    pub data: Vec<u8>,
}

impl Representation {
    pub fn is_rich_text(&self) -> bool {
        matches!(
            self.type_id.as_str(),
            "public.rtf" | "public.html" | "com.apple.flat-rtfd"
        )
    }

    pub fn plain_text(text: &str) -> Self {
        Self {
            item_index: 0,
            type_id: "public.utf8-plain-text".into(),
            data: text.as_bytes().to_vec(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardSnapshot {
    pub formats: Vec<Representation>,
    pub file_paths: Vec<PathBuf>,
    pub source_app: Option<String>,
    pub source_app_name: Option<String>,
    pub allow_external_processing: bool,
}
