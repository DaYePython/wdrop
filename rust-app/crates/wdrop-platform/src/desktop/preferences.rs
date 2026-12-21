use super::Platform;
use serde_json::{Map, Value};
use std::{
    path::PathBuf,
    sync::{Mutex, OnceLock},
};
use wdrop_domain::{PreferenceKey, RegisteredPreferenceDefaults, SheetCardSize, Zone};

#[cfg(feature = "native-smoke")]
static SMOKE_PREFERENCES: OnceLock<Mutex<Map<String, Value>>> = OnceLock::new();

fn preferences() -> &'static Mutex<Map<String, Value>> {
    #[cfg(feature = "native-smoke")]
    if let Some(preferences) = SMOKE_PREFERENCES.get() {
        return preferences;
    }
    static PREFS: OnceLock<Mutex<Map<String, Value>>> = OnceLock::new();
    PREFS.get_or_init(|| Mutex::new(load_preferences()))
}

fn preferences_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("wdrop")
        .join("rust-dev.json")
}

fn load_preferences() -> Map<String, Value> {
    std::fs::read_to_string(preferences_path())
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

fn save_preferences(map: &Map<String, Value>) {
    #[cfg(feature = "native-smoke")]
    if SMOKE_PREFERENCES.get().is_some() {
        return;
    }
    let path = preferences_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let value = Value::Object(map.clone());
    if let Ok(text) = serde_json::to_string_pretty(&value) {
        let _ = std::fs::write(path, text);
    }
}

fn read_value(key: &str) -> Option<Value> {
    preferences().lock().ok()?.get(key).cloned()
}

fn write_value(key: &str, value: Value) {
    if let Ok(mut prefs) = preferences().lock() {
        prefs.insert(key.to_owned(), value);
        save_preferences(&prefs);
    }
}

fn remove_value(key: &str) {
    if let Ok(mut prefs) = preferences().lock() {
        prefs.remove(key);
        save_preferences(&prefs);
    }
}

impl Platform {
    #[cfg(feature = "native-smoke")]
    pub fn isolate_smoke_preferences() {
        SMOKE_PREFERENCES.get_or_init(Mutex::default);
    }

    #[cfg(feature = "native-smoke")]
    pub fn clear_smoke_preferences() {
        if let Some(preferences) = SMOKE_PREFERENCES.get() {
            preferences.lock().unwrap().clear();
        }
    }

    pub fn sync_preferences() -> bool {
        if let Ok(prefs) = preferences().lock() {
            save_preferences(&prefs);
        }
        true
    }

    pub fn preference_data(key: &str) -> Option<Vec<u8>> {
        let value = read_value(key)?;
        let array = value.as_array()?;
        Some(
            array
                .iter()
                .filter_map(Value::as_u64)
                .filter_map(|value| u8::try_from(value).ok())
                .collect(),
        )
    }

    pub fn set_preference_data(key: &str, value: &[u8]) {
        write_value(
            key,
            Value::Array(value.iter().map(|byte| Value::from(*byte)).collect()),
        );
    }

    pub fn has_preference_fields(key: &str) -> bool {
        read_value(key).is_some_and(|value| value.is_object())
    }

    pub fn preference_fields(key: &str) -> (String, String) {
        let value = read_value(key).unwrap_or(Value::Null);
        (
            value
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            value
                .get("baseURL")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        )
    }

    pub fn set_preference_fields(key: &str, model: &str, base_url: &str) {
        let mut fields = Map::new();
        fields.insert("model".into(), Value::String(model.to_owned()));
        fields.insert("baseURL".into(), Value::String(base_url.to_owned()));
        write_value(key, Value::Object(fields));
    }

    pub fn clipboard_preferences() -> RegisteredPreferenceDefaults {
        let mut prefs = RegisteredPreferenceDefaults::default();
        for (key, value) in [
            (
                PreferenceKey::RECORDS_CLIPBOARD,
                &mut prefs.records_clipboard,
            ),
            (
                PreferenceKey::CLIPBOARD_RECORDS_AUTO_GENERATED,
                &mut prefs.clipboard_records_auto_generated,
            ),
            (
                PreferenceKey::CLIPBOARD_MOVES_PASTED_TO_FRONT,
                &mut prefs.clipboard_moves_pasted_to_front,
            ),
            (
                PreferenceKey::FETCHES_LINK_TITLES,
                &mut prefs.fetches_link_titles,
            ),
        ] {
            if let Some(stored) = read_value(key).and_then(|value| value.as_bool()) {
                *value = stored;
            }
        }
        for (key, value) in [
            (
                PreferenceKey::CLIPBOARD_MAXIMUM_ITEM_SIZE_MB,
                &mut prefs.clipboard_maximum_item_size_mb,
            ),
            (
                PreferenceKey::CLIPBOARD_MAXIMUM_TOTAL_SIZE_MB,
                &mut prefs.clipboard_maximum_total_size_mb,
            ),
            (
                PreferenceKey::CLIPBOARD_MAXIMUM_ITEM_COUNT,
                &mut prefs.clipboard_maximum_item_count,
            ),
            (
                PreferenceKey::CLIPBOARD_RETENTION_DAYS,
                &mut prefs.clipboard_retention_days,
            ),
            (
                PreferenceKey::CLIPBOARD_SENSITIVE_RETENTION_HOURS,
                &mut prefs.clipboard_sensitive_retention_hours,
            ),
            (PreferenceKey::SHELF_IDLE_DAYS, &mut prefs.shelf_idle_days),
            (
                PreferenceKey::RECENTLY_DELETED_DAYS,
                &mut prefs.recently_deleted_days,
            ),
        ] {
            if let Some(stored) = read_value(key).and_then(|value| value.as_i64()) {
                *value = stored;
            }
        }
        if let Some(apps) = read_value(PreferenceKey::CLIPBOARD_IGNORED_APPS)
            .and_then(|value| value.as_array().cloned())
        {
            prefs.clipboard_ignored_apps = apps
                .into_iter()
                .filter_map(|value| value.as_str().map(str::to_owned))
                .collect();
        }
        prefs
    }

    pub fn opening_sheet_tab() -> Zone {
        let default_tab = Self::preference_string(PreferenceKey::SHEET_DEFAULT_TAB, "");
        let last_tab = Self::preference_string(PreferenceKey::SHEET_LAST_TAB, "");
        RegisteredPreferenceDefaults::opening_sheet_tab(
            Some(default_tab.as_str()),
            Some(last_tab.as_str()),
        )
    }

    pub fn sheet_card_size() -> SheetCardSize {
        let card_size = Self::preference_string(PreferenceKey::SHEET_CARD_SIZE, "");
        RegisteredPreferenceDefaults::card_size(Some(card_size.as_str()))
    }

    pub fn remember_sheet_tab(zone: Zone) {
        Self::set_preference_string(PreferenceKey::SHEET_LAST_TAB, zone.as_db_value());
    }

    pub fn prefers_simplified_chinese() -> bool {
        let locale = sys_locale::get_locale().unwrap_or_else(|| "en".into());
        let locale = locale.to_ascii_lowercase();
        locale.starts_with("zh-hans")
            || locale.starts_with("zh-cn")
            || locale.starts_with("zh-sg")
            || locale == "zh"
    }

    pub fn preference_bool(key: &str, fallback: bool) -> bool {
        read_value(key)
            .and_then(|value| value.as_bool())
            .unwrap_or(fallback)
    }

    pub fn preference_integer(key: &str, fallback: i64) -> i64 {
        read_value(key)
            .and_then(|value| value.as_i64())
            .unwrap_or(fallback)
    }

    pub fn preference_double(key: &str, fallback: f64) -> f64 {
        read_value(key)
            .and_then(|value| value.as_f64())
            .unwrap_or(fallback)
    }

    pub fn preference_string(key: &str, fallback: &str) -> String {
        read_value(key)
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_else(|| fallback.to_owned())
    }

    pub fn preference_strings(key: &str) -> Vec<String> {
        read_value(key)
            .and_then(|value| value.as_array().cloned())
            .map(|values| {
                values
                    .into_iter()
                    .filter_map(|value| value.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn set_preference_bool(key: &str, value: bool) {
        write_value(key, Value::Bool(value));
    }

    pub fn set_preference_integer(key: &str, value: i64) {
        write_value(key, Value::from(value));
    }

    pub fn set_preference_double(key: &str, value: f64) {
        write_value(key, Value::from(value));
    }

    pub fn set_preference_string(key: &str, value: &str) {
        write_value(key, Value::String(value.to_owned()));
    }

    pub fn set_preference_strings(key: &str, values: &[String]) {
        write_value(
            key,
            Value::Array(values.iter().cloned().map(Value::String).collect()),
        );
    }

    pub fn remove_preference(key: &str) {
        remove_value(key);
    }
}
