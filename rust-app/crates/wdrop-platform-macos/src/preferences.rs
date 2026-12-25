use crate::PlatformCapabilities;
use objc2::{AnyThread, rc::Retained};
use objc2_foundation::{
    NSArray, NSBundle, NSData, NSDictionary, NSLocale, NSString, NSUserDefaults, ns_string,
};
use wdrop_domain::{PreferenceKey, RegisteredPreferenceDefaults, SheetCardSize, Zone};

const DEVELOPMENT_SUITE: &str = "com.yepyeel.wdrop.rust.dev";

#[cfg(feature = "native-smoke")]
static SMOKE_SUITE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

impl PlatformCapabilities {
    pub fn app_data_directory() -> Option<std::path::PathBuf> {
        let name = NSBundle::mainBundle()
            .objectForInfoDictionaryKey(&NSString::from_str("WdropDataDirectory"))?
            .downcast::<NSString>()
            .ok()?
            .to_string();
        if name.is_empty() || name == "." || name == ".." || name.contains('/') {
            return None;
        }
        let home = std::env::var_os("HOME")?;
        Some(
            std::path::PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join(name),
        )
    }
}

#[cfg(feature = "native-smoke")]
impl PlatformCapabilities {
    pub fn smoke_preferences_isolated() -> bool {
        SMOKE_SUITE.get().is_some()
    }

    pub fn isolate_smoke_preferences() {
        SMOKE_SUITE.get_or_init(|| {
            format!(
                "{DEVELOPMENT_SUITE}.smoke.{}",
                objc2_foundation::NSUUID::UUID().UUIDString()
            )
        });
    }

    pub fn clear_smoke_preferences() {
        if let Some(suite) = SMOKE_SUITE.get() {
            NSUserDefaults::standardUserDefaults()
                .removePersistentDomainForName(&NSString::from_str(suite));
        }
    }
}

impl PlatformCapabilities {
    pub fn sync_preferences() -> bool {
        SheetPreferences::open(DEVELOPMENT_SUITE).synchronize()
    }

    pub fn preference_data(key: &str) -> Option<Vec<u8>> {
        let defaults = SheetPreferences::open(DEVELOPMENT_SUITE).0?;
        defaults
            .dataForKey(&NSString::from_str(key))
            .map(|data| data.to_vec())
    }

    pub fn set_preference_data(key: &str, value: &[u8]) {
        if let Some(defaults) = SheetPreferences::open(DEVELOPMENT_SUITE).0 {
            // SAFETY: NSData is a property list value.
            unsafe {
                defaults
                    .setObject_forKey(Some(&NSData::with_bytes(value)), &NSString::from_str(key))
            };
        }
    }

    pub fn has_preference_fields(key: &str) -> bool {
        SheetPreferences::open(DEVELOPMENT_SUITE)
            .0
            .and_then(|defaults| defaults.dictionaryForKey(&NSString::from_str(key)))
            .is_some()
    }

    pub fn preference_fields(key: &str) -> (String, String) {
        SheetPreferences::open(DEVELOPMENT_SUITE).fields(key)
    }

    pub fn set_preference_fields(key: &str, model: &str, base_url: &str) {
        SheetPreferences::open(DEVELOPMENT_SUITE).set_fields(key, model, base_url);
    }

    pub fn clipboard_preferences() -> RegisteredPreferenceDefaults {
        SheetPreferences::open(DEVELOPMENT_SUITE).clipboard_preferences()
    }

    pub fn opening_sheet_tab() -> Zone {
        SheetPreferences::open(DEVELOPMENT_SUITE).opening_tab()
    }

    pub fn sheet_card_size() -> SheetCardSize {
        SheetPreferences::open(DEVELOPMENT_SUITE).card_size()
    }

    /// Save the tab when dismissing the Sheet, including when it always opens on Clipboard.
    pub fn remember_sheet_tab(zone: Zone) {
        SheetPreferences::open(DEVELOPMENT_SUITE).remember_tab(zone);
    }

    pub fn prefers_simplified_chinese() -> bool {
        SheetPreferences::open(DEVELOPMENT_SUITE).prefers_simplified_chinese()
    }

    pub fn preference_bool(key: &str, fallback: bool) -> bool {
        SheetPreferences::open(DEVELOPMENT_SUITE).bool(key, fallback)
    }

    pub fn preference_integer(key: &str, fallback: i64) -> i64 {
        SheetPreferences::open(DEVELOPMENT_SUITE).integer(key, fallback)
    }

    pub fn preference_double(key: &str, fallback: f64) -> f64 {
        SheetPreferences::open(DEVELOPMENT_SUITE).double(key, fallback)
    }

    pub fn preference_string(key: &str, fallback: &str) -> String {
        SheetPreferences::open(DEVELOPMENT_SUITE)
            .string(key)
            .unwrap_or_else(|| fallback.to_owned())
    }

    pub fn preference_strings(key: &str) -> Vec<String> {
        SheetPreferences::open(DEVELOPMENT_SUITE).strings(key)
    }

    pub fn set_preference_bool(key: &str, value: bool) {
        SheetPreferences::open(DEVELOPMENT_SUITE).set_bool(key, value);
    }

    pub fn set_preference_integer(key: &str, value: i64) {
        SheetPreferences::open(DEVELOPMENT_SUITE).set_integer(key, value);
    }

    pub fn set_preference_double(key: &str, value: f64) {
        SheetPreferences::open(DEVELOPMENT_SUITE).set_double(key, value);
    }

    pub fn set_preference_string(key: &str, value: &str) {
        SheetPreferences::open(DEVELOPMENT_SUITE).set_string(key, value);
    }

    pub fn set_preference_strings(key: &str, values: &[String]) {
        SheetPreferences::open(DEVELOPMENT_SUITE).set_strings(key, values);
    }

    pub fn remove_preference(key: &str) {
        SheetPreferences::open(DEVELOPMENT_SUITE).remove(key);
    }
}

struct SheetPreferences(Option<Retained<NSUserDefaults>>);

impl SheetPreferences {
    fn synchronize(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|defaults| defaults.synchronize())
    }

    fn open(suite: &str) -> Self {
        #[cfg(feature = "native-smoke")]
        let suite = if suite == DEVELOPMENT_SUITE {
            SMOKE_SUITE.get().map_or(suite, String::as_str)
        } else {
            suite
        };
        let identifier = NSBundle::mainBundle().bundleIdentifier();
        if suite == DEVELOPMENT_SUITE
            && identifier.as_deref() == Some(ns_string!("com.yepyeel.wdrop"))
        {
            return Self(Some(NSUserDefaults::standardUserDefaults()));
        }
        let suite = NSString::from_str(suite);
        // AppKit disallows passing the running app's own bundle ID to initWithSuiteName:.
        // The standalone Cargo executable needs the explicit suite to use the same domain.
        if identifier.as_deref() == Some(&*suite) {
            Self(Some(NSUserDefaults::standardUserDefaults()))
        } else {
            Self(NSUserDefaults::initWithSuiteName(
                NSUserDefaults::alloc(),
                Some(&suite),
            ))
        }
    }

    fn fields(&self, key: &str) -> (String, String) {
        let dictionary = self
            .0
            .as_ref()
            .and_then(|d| d.dictionaryForKey(&NSString::from_str(key)));
        let field = |name: &NSString| {
            dictionary
                .as_ref()
                .and_then(|dict| dict.objectForKey(name))
                .and_then(|value| value.downcast::<NSString>().ok())
                .map(|value| value.to_string())
                .unwrap_or_default()
        };
        (field(ns_string!("model")), field(ns_string!("baseURL")))
    }

    fn set_fields(&self, key: &str, model: &str, base_url: &str) {
        let Some(defaults) = &self.0 else { return };
        let dictionary = NSDictionary::<NSString, NSString>::from_retained_objects(
            &[ns_string!("model"), ns_string!("baseURL")],
            &[NSString::from_str(model), NSString::from_str(base_url)],
        );
        // SAFETY: The dictionary consists exclusively of property list strings.
        unsafe { defaults.setObject_forKey(Some(&dictionary), &NSString::from_str(key)) };
    }

    fn string(&self, key: &str) -> Option<String> {
        self.0
            .as_ref()?
            .stringForKey(&NSString::from_str(key))
            .map(|value| value.to_string())
    }

    fn bool(&self, key: &str, fallback: bool) -> bool {
        let Some(defaults) = &self.0 else {
            return fallback;
        };
        let name = NSString::from_str(key);
        if defaults.objectForKey(&name).is_some() {
            defaults.boolForKey(&name)
        } else {
            fallback
        }
    }

    fn integer(&self, key: &str, fallback: i64) -> i64 {
        let Some(defaults) = &self.0 else {
            return fallback;
        };
        let name = NSString::from_str(key);
        if defaults.objectForKey(&name).is_some() {
            defaults.integerForKey(&name) as i64
        } else {
            fallback
        }
    }

    fn double(&self, key: &str, fallback: f64) -> f64 {
        let Some(defaults) = &self.0 else {
            return fallback;
        };
        let name = NSString::from_str(key);
        if defaults.objectForKey(&name).is_some() {
            defaults.doubleForKey(&name)
        } else {
            fallback
        }
    }

    fn strings(&self, key: &str) -> Vec<String> {
        self.0
            .as_ref()
            .and_then(|defaults| defaults.stringArrayForKey(&NSString::from_str(key)))
            .map(|values| values.iter().map(|value| value.to_string()).collect())
            .unwrap_or_default()
    }

    fn set_bool(&self, key: &str, value: bool) {
        if let Some(defaults) = &self.0 {
            defaults.setBool_forKey(value, &NSString::from_str(key));
        }
    }

    fn set_integer(&self, key: &str, value: i64) {
        if let Some(defaults) = &self.0 {
            defaults.setInteger_forKey(value as isize, &NSString::from_str(key));
        }
    }

    fn set_double(&self, key: &str, value: f64) {
        if let Some(defaults) = &self.0 {
            defaults.setDouble_forKey(value, &NSString::from_str(key));
        }
    }

    fn set_string(&self, key: &str, value: &str) {
        if let Some(defaults) = &self.0 {
            let key = NSString::from_str(key);
            let value = NSString::from_str(value);
            // SAFETY: NSString values are supported UserDefaults property-list objects.
            unsafe { defaults.setObject_forKey(Some(&value), &key) };
        }
    }

    fn set_strings(&self, key: &str, values: &[String]) {
        if let Some(defaults) = &self.0 {
            let values = NSArray::from_retained_slice(
                &values
                    .iter()
                    .map(|value| NSString::from_str(value))
                    .collect::<Vec<_>>(),
            );
            let key = NSString::from_str(key);
            // SAFETY: The array contains only NSString property-list values.
            unsafe { defaults.setObject_forKey(Some(&values), &key) };
        }
    }

    fn remove(&self, key: &str) {
        if let Some(defaults) = &self.0 {
            defaults.removeObjectForKey(&NSString::from_str(key));
        }
    }

    fn clipboard_preferences(&self) -> RegisteredPreferenceDefaults {
        let mut prefs = RegisteredPreferenceDefaults::default();
        let Some(defaults) = &self.0 else {
            return prefs;
        };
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
            let name = NSString::from_str(key);
            if defaults.objectForKey(&name).is_some() {
                *value = defaults.boolForKey(&name);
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
            let name = NSString::from_str(key);
            if defaults.objectForKey(&name).is_some() {
                *value = defaults.integerForKey(&name) as i64;
            }
        }
        if let Some(apps) =
            defaults.stringArrayForKey(&NSString::from_str(PreferenceKey::CLIPBOARD_IGNORED_APPS))
        {
            prefs.clipboard_ignored_apps = apps.iter().map(|app| app.to_string()).collect();
        }
        prefs
    }

    fn opening_tab(&self) -> Zone {
        RegisteredPreferenceDefaults::opening_sheet_tab(
            self.string(PreferenceKey::SHEET_DEFAULT_TAB).as_deref(),
            self.string(PreferenceKey::SHEET_LAST_TAB).as_deref(),
        )
    }

    fn card_size(&self) -> SheetCardSize {
        RegisteredPreferenceDefaults::card_size(
            self.string(PreferenceKey::SHEET_CARD_SIZE).as_deref(),
        )
    }

    fn remember_tab(&self, zone: Zone) {
        let Some(defaults) = &self.0 else { return };
        let value = zone.as_db_value();
        if self.string(PreferenceKey::SHEET_LAST_TAB).as_deref() != Some(value) {
            let key = NSString::from_str(PreferenceKey::SHEET_LAST_TAB);
            let value = NSString::from_str(value);
            // SAFETY: NSString is a property-list value supported by NSUserDefaults.
            unsafe { defaults.setObject_forKey(Some(&value), &key) };
        }
    }

    fn prefers_simplified_chinese(&self) -> bool {
        let languages = self
            .0
            .as_ref()
            .and_then(|defaults| defaults.stringArrayForKey(ns_string!("AppleLanguages")))
            .unwrap_or_else(NSLocale::preferredLanguages);
        languages
            .iter()
            .find_map(|language| {
                let tag = language.to_string().to_ascii_lowercase();
                let mut parts = tag.split(['-', '_']);
                match (parts.next(), parts.next()) {
                    (Some("en"), _) => Some(false),
                    (Some("zh"), Some("hans" | "cn" | "sg")) => Some(true),
                    _ => None,
                }
            })
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::{NSArray, NSUUID};

    struct TemporarySuite(String);

    impl TemporarySuite {
        fn new() -> Self {
            Self(format!(
                "{DEVELOPMENT_SUITE}.test.{}",
                NSUUID::UUID().UUIDString()
            ))
        }

        fn preferences(&self) -> SheetPreferences {
            SheetPreferences::open(&self.0)
        }

        fn set(&self, key: &str, value: &str) {
            let defaults = self.preferences().0.unwrap();
            // SAFETY: Both the value and its key are NSStrings.
            unsafe {
                defaults
                    .setObject_forKey(Some(&NSString::from_str(value)), &NSString::from_str(key));
            }
        }
    }

    impl Drop for TemporarySuite {
        fn drop(&mut self) {
            if let Some(defaults) = self.preferences().0 {
                defaults.removePersistentDomainForName(&NSString::from_str(&self.0));
            }
        }
    }

    #[test]
    fn helper_can_read_synchronized_settings_from_its_suite() {
        let suite = TemporarySuite::new();
        let prefs = suite.preferences();
        prefs.set_bool(PreferenceKey::AGENT_ACCESS_ENABLED, true);
        prefs.set_bool(PreferenceKey::FETCHES_LINK_TITLES, true);
        assert!(prefs.synchronize());
        let reopened = suite.preferences();
        assert!(reopened.bool(PreferenceKey::AGENT_ACCESS_ENABLED, false));
        assert!(reopened.clipboard_preferences().fetches_link_titles);
        assert!(!SheetPreferences(None).synchronize());
    }

    #[test]
    fn recorder_and_cleanup_use_current_values_including_explicit_empty_and_zero() {
        let suite = TemporarySuite::new();
        let prefs = suite.preferences();
        let defaults = RegisteredPreferenceDefaults::default();
        assert_eq!(prefs.clipboard_preferences(), defaults);
        prefs.set_bool(PreferenceKey::RECORDS_CLIPBOARD, false);
        prefs.set_bool(PreferenceKey::CLIPBOARD_RECORDS_AUTO_GENERATED, true);
        prefs.set_strings(PreferenceKey::CLIPBOARD_IGNORED_APPS, &[]);
        prefs.set_integer(PreferenceKey::CLIPBOARD_MAXIMUM_ITEM_SIZE_MB, 5);
        prefs.set_integer(PreferenceKey::CLIPBOARD_MAXIMUM_TOTAL_SIZE_MB, 512);
        prefs.set_integer(PreferenceKey::CLIPBOARD_MAXIMUM_ITEM_COUNT, 500);
        prefs.set_integer(PreferenceKey::CLIPBOARD_RETENTION_DAYS, 0);
        prefs.set_integer(PreferenceKey::CLIPBOARD_SENSITIVE_RETENTION_HOURS, 1);
        prefs.set_integer(PreferenceKey::SHELF_IDLE_DAYS, 0);
        prefs.set_integer(PreferenceKey::RECENTLY_DELETED_DAYS, 7);
        let policy = suite.preferences().clipboard_preferences();
        assert!(!policy.records_clipboard);
        assert!(policy.clipboard_records_auto_generated);
        assert!(policy.clipboard_ignored_apps.is_empty());
        assert_eq!(policy.clipboard_maximum_item_size_mb, 5);
        assert_eq!(policy.clipboard_maximum_total_size_mb, 512);
        assert_eq!(policy.clipboard_maximum_item_count, 500);
        assert_eq!(policy.clipboard_retention_days, 0);
        assert_eq!(policy.clipboard_sensitive_retention_hours, 1);
        assert_eq!(policy.shelf_idle_days, 0);
        assert_eq!(policy.recently_deleted_days, 7);

        prefs.remove(PreferenceKey::CLIPBOARD_IGNORED_APPS);
        assert_eq!(
            prefs.clipboard_preferences().clipboard_ignored_apps,
            defaults.clipboard_ignored_apps
        );
    }

    #[test]
    fn last_used_tab_survives_reopening_and_is_isolated_to_its_suite() {
        let suite = TemporarySuite::new();
        let other = TemporarySuite::new();
        suite.preferences().remember_tab(Zone::Library);
        assert_eq!(suite.preferences().opening_tab(), Zone::Clipboard);
        suite.set("sheet.defaultTab", "lastUsed");
        other.set("sheet.defaultTab", "lastUsed");
        assert_eq!(suite.preferences().opening_tab(), Zone::Library);
        assert_eq!(other.preferences().opening_tab(), Zone::Clipboard);
        suite.preferences().remember_tab(Zone::Shelf);
        assert_eq!(
            suite.preferences().string("sheet.lastTab").as_deref(),
            Some("shelf")
        );
        suite.set("sheet.lastTab", "missing");
        assert_eq!(suite.preferences().opening_tab(), Zone::Clipboard);
    }

    #[test]
    fn card_size_follows_native_updates_and_falls_back_to_medium() {
        let suite = TemporarySuite::new();
        let preferences = suite.preferences();
        assert_eq!(preferences.card_size(), SheetCardSize::Medium);
        suite.set("sheet.cardSize", "small");
        assert_eq!(preferences.card_size(), SheetCardSize::Small);
        suite.set("sheet.cardSize", "large");
        assert_eq!(preferences.card_size(), SheetCardSize::Large);
        suite.set("sheet.cardSize", "unknown");
        assert_eq!(preferences.card_size(), SheetCardSize::Medium);
    }

    #[test]
    fn app_language_order_selects_the_first_supported_translation() {
        let suite = TemporarySuite::new();
        let defaults = suite.preferences().0.unwrap();
        for (tags, chinese) in [
            (["fr", "zh-Hans-US", "en"], true),
            (["zh-SG", "ja", "en"], true),
            (["zh_CN", "zh-Hant", "en"], true),
            (["en-GB", "zh-CN", "ja"], false),
            (["zh-Hant-CN", "ja", "fr"], false),
        ] {
            let languages = NSArray::from_retained_slice(&tags.map(NSString::from_str));
            // SAFETY: The language array contains only NSStrings.
            unsafe { defaults.setObject_forKey(Some(&languages), ns_string!("AppleLanguages")) };
            assert_eq!(
                suite.preferences().prefers_simplified_chinese(),
                chinese,
                "{tags:?}"
            );
        }
    }
}
