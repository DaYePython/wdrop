mod agent;
mod categories;
mod classification;
mod clipboard;
mod fingerprint;
mod item;
mod preferences;
mod search_highlight;
mod sensitive;

pub use agent::{
    AgentActivityEntry, AgentActivityItem, AgentActivityItemStatus, AgentActivityRecord,
    AgentClientAccess, AgentClientRecord, AgentDecision, AgentSearchConstraints, AgentVisibility,
};
pub use categories::{BUILT_IN, category_keys_for_query, category_title};
pub use classification::{
    ClassificationDecision, ClassificationPlan, ClassificationScope, ClassificationUsage,
};
pub use clipboard::{ClipboardSnapshot, Representation};
pub use fingerprint::{file_paths_fingerprint, representation_fingerprint, sha256_hex};
pub use item::{CategorySource, Item, ItemKind, ReferenceHealth, StorageMode, Zone, item_excerpt};
pub use preferences::{
    ClassificationProvider, DEFAULT_IGNORED_APPS, GeneralModelProvider, PreferenceKey,
    RegisteredPreferenceDefaults, SheetCardSize, SheetDefaultTab, is_app_ignored,
    is_source_app_ignored,
};
pub use search_highlight::{SearchHighlight, fold as fold_search_text};
pub use sensitive::{contains_sensitive_content, is_card_number};
