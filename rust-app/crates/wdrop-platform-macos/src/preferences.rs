use crate::PlatformCapabilities;
use objc2::{AnyThread, rc::Retained};
use objc2_foundation::{NSBundle, NSLocale, NSString, NSUserDefaults, ns_string};
use wdrop_domain::{PreferenceKey, RegisteredPreferenceDefaults, SheetCardSize, Zone};

const DEVELOPMENT_SUITE: &str = "com.yepyeel.wdrop.rust.dev";

impl PlatformCapabilities {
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
}

struct SheetPreferences(Option<Retained<NSUserDefaults>>);

impl SheetPreferences {
    fn open(suite: &str) -> Self {
        let suite = NSString::from_str(suite);
        // AppKit disallows passing the running app's own bundle ID to initWithSuiteName:.
        // The standalone Cargo executable needs the explicit suite to use the same domain.
        if NSBundle::mainBundle().bundleIdentifier().as_deref() == Some(&*suite) {
            Self(Some(NSUserDefaults::standardUserDefaults()))
        } else {
            Self(NSUserDefaults::initWithSuiteName(
                NSUserDefaults::alloc(),
                Some(&suite),
            ))
        }
    }

    fn string(&self, key: &str) -> Option<String> {
        self.0
            .as_ref()?
            .stringForKey(&NSString::from_str(key))
            .map(|value| value.to_string())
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
