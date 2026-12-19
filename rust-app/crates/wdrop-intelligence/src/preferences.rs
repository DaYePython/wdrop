use wdrop_domain::{ClassificationScope, PreferenceKey as Pref};

pub const MIGRATED_SERVICE_SETTINGS_KEY: &str = "classification.hasMigratedServiceSettings";

pub const CLASSIFICATION_ZONES: [(&str, &str, &str); 3] = [
    (
        "Clipboard",
        Pref::CLASSIFICATION_CLIPBOARD,
        Pref::CLASSIFICATION_CLIPBOARD_SINCE,
    ),
    (
        "Shelf",
        Pref::CLASSIFICATION_SHELF,
        Pref::CLASSIFICATION_SHELF_SINCE,
    ),
    (
        "Library",
        Pref::CLASSIFICATION_LIBRARY,
        Pref::CLASSIFICATION_LIBRARY_SINCE,
    ),
];

pub fn is_classification_enabled(
    enabled: bool,
    has_shown_disclosure: bool,
    enabled_since: f64,
) -> bool {
    enabled && has_shown_disclosure && enabled_since > 0.0
}

pub fn clamp_threshold(raw: f64) -> f64 {
    raw.clamp(0.0, 1.0)
}

pub fn clamp_excerpt_length(raw: i64) -> usize {
    raw.clamp(0, 4_000) as usize
}

pub fn build_classification_scope(
    enabled_since: f64,
    zone_flags_and_sinces: [(bool, f64); 3],
    ignored_apps: Vec<String>,
    excerpt_length: i64,
    epoch: i64,
) -> ClassificationScope {
    let since = zone_flags_and_sinces
        .map(|(included, zone_since)| included.then(|| enabled_since.max(zone_since)));
    ClassificationScope {
        since,
        ignored_apps,
        excerpt_length: clamp_excerpt_length(excerpt_length),
        epoch,
    }
}
