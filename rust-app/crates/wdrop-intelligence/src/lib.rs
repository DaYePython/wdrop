mod catalog;
mod credentials;
mod links;
mod preferences;
mod provider;
mod queue;
mod suggester;
mod usage;

pub use catalog::{Catalog, Custom, estimate_tokens, manual_only};
pub use credentials::{
    CredentialStore, MemoryCredentialStore, SystemCredentialStore, mask_api_key,
};
pub use links::{
    LinkBatchOutcome, ParsedLinkMetadata, parse_link_head_metadata, process_link_metadata_batch,
};
pub use preferences::{
    CLASSIFICATION_ZONES, MIGRATED_SERVICE_SETTINGS_KEY, build_classification_scope,
    clamp_excerpt_length, clamp_threshold, is_classification_enabled,
};
pub use provider::{Client, Decision, Failure, Provider, QUESTION, Settings};
pub use queue::{QUEUE_CONCURRENCY, QueueHost, QueueStatus, Worker};
pub use suggester::{
    CategoryProposal, SUGGESTER_SYSTEM_PROMPT, SuggestedCategory, SuggestionTrial,
    parse_and_register_proposals, suggester_json_schema,
};
pub use usage::{
    JEV_COST_PER_MILLION_TOKENS, estimated_cost_usd, format_estimated_cost, tracks_usage,
};
