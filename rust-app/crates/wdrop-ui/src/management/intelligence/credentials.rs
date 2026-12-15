use super::{Failure, Provider};
#[cfg(not(test))]
use objc2_foundation::NSBundle;
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};
use std::sync::OnceLock;

const ITEM_NOT_FOUND: i32 = -25300; // errSecItemNotFound
const DEVELOPMENT_BUNDLE: &str = "com.yepyeel.wdrop.rust.dev";

pub(super) struct KeychainCredentialStore {
    service: String,
    #[cfg(test)]
    denial: Option<security_framework::base::Error>,
}

impl KeychainCredentialStore {
    pub(super) fn current() -> &'static Self {
        // A smoke session can start after the normal preferences have been opened.
        #[cfg(feature = "native-smoke")]
        if super::Mac::smoke_preferences_isolated() {
            return Self::isolated();
        }
        #[cfg(test)]
        return Self::isolated();
        #[cfg(not(test))]
        {
            static APP: OnceLock<KeychainCredentialStore> = OnceLock::new();
            APP.get_or_init(|| {
                let bundle = NSBundle::mainBundle()
                    .bundleIdentifier()
                    .map(|id| id.to_string());
                Self::for_bundle(bundle.as_deref())
            })
        }
    }

    #[cfg(any(test, feature = "native-smoke"))]
    fn isolated() -> &'static Self {
        static FIXTURE: OnceLock<KeychainCredentialStore> = OnceLock::new();
        FIXTURE.get_or_init(|| {
            Self::for_bundle(Some(&format!("wdrop.tests.{}", uuid::Uuid::new_v4())))
        })
    }

    fn for_bundle(bundle: Option<&str>) -> Self {
        // Cargo launches the development executable without an app bundle.
        let bundle = bundle
            .filter(|id| !id.is_empty())
            .unwrap_or(DEVELOPMENT_BUNDLE);
        Self {
            service: format!("{bundle}.classification"),
            #[cfg(test)]
            denial: None,
        }
    }

    fn access<T>(
        &self,
        provider: Provider,
        operation: impl FnOnce(&str, &str) -> security_framework::base::Result<T>,
    ) -> security_framework::base::Result<T> {
        #[cfg(test)]
        if let Some(error) = self.denial {
            return Err(error);
        }
        operation(&self.service, provider.account())
    }

    pub(super) fn read(&self, provider: Provider) -> Result<Option<String>, Failure> {
        match self.access(provider, get_generic_password) {
            Ok(bytes) => String::from_utf8(bytes)
                .map(|key| Some(key).filter(|value| !value.trim().is_empty()))
                .map_err(|_| Failure::Keychain),
            Err(err) if err.code() == ITEM_NOT_FOUND => Ok(None),
            Err(_) => Err(Failure::Keychain),
        }
    }

    pub(super) fn save(&self, provider: Provider, key: &str) -> Result<(), Failure> {
        let key = key.trim();
        if key.is_empty() {
            return Err(Failure::MissingKey);
        }
        self.access(provider, |service, account| {
            set_generic_password(service, account, key.as_bytes())
        })
        .map_err(|_| Failure::KeychainSave)
    }

    pub(super) fn delete(&self, provider: Provider) -> Result<(), Failure> {
        match self.access(provider, delete_generic_password) {
            Ok(()) => Ok(()),
            Err(err) if err.code() == ITEM_NOT_FOUND => Ok(()),
            Err(_) => Err(Failure::Keychain),
        }
    }
}

// The preferences suite and current Keychain service are shared across threads.
// Run each test that changes the app's credentials apart from other GPUI windows.
#[cfg(test)]
pub(in crate::management) fn in_fixture_process() -> bool {
    const CHILD: &str = "WDROP_CREDENTIAL_FIXTURE";
    let thread = std::thread::current();
    let test = thread.name().expect("named Rust test");
    assert!(test.starts_with("management::"));
    if std::env::var(CHILD).as_deref() == Ok(test) {
        return true;
    }
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test])
        .env(CHILD, test)
        .status()
        .unwrap();
    assert!(status.success(), "isolated test {test} failed");
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denied_keychain_operations_preserve_the_previous_key() {
        let provider = Provider::Jev;
        let mut fixture = Fixture(KeychainCredentialStore::for_bundle(Some(&format!(
            "wdrop.tests.{}",
            uuid::Uuid::new_v4()
        ))));
        let store = &mut fixture.0;
        let value = uuid::Uuid::new_v4().to_string();
        store.save(provider, &value).unwrap();
        for code in [-25293, -25308, -128] {
            // Authentication failed, interaction unavailable, user canceled.
            store.denial = Some(security_framework::base::Error::from_code(code));
            assert!(matches!(store.read(provider), Err(Failure::Keychain)));
            let failure = store.save(provider, "replacement").unwrap_err();
            assert_eq!(failure, Failure::KeychainSave);
            assert_eq!(failure.message(true), "无法把 API Key 保存到钥匙串。");
            assert_eq!(
                failure.message(false),
                "The API key couldn't be saved to the keychain."
            );
            assert_eq!(store.delete(provider), Err(Failure::Keychain));
            store.denial = None;
            assert!(store.read(provider).unwrap().as_ref() == Some(&value));
        }
        assert_eq!(store.save(provider, "   "), Err(Failure::MissingKey));
        assert!(store.read(provider).unwrap().as_ref() == Some(&value));
    }

    const ACCOUNTS: [(Provider, &str); 4] = [
        (Provider::Jev, "typeSafe"),
        (Provider::Decisions, "openAI"),
        (Provider::Anthropic, "generalModel.anthropic"),
        (Provider::Chat, "generalModel.openAI"),
    ];

    struct Fixture(KeychainCredentialStore);

    impl Drop for Fixture {
        fn drop(&mut self) {
            for (_, account) in ACCOUNTS {
                let _ = delete_generic_password(&self.0.service, account);
            }
        }
    }

    #[test]
    fn native_keychain_keeps_builds_and_provider_accounts_separate() {
        let prefix = format!("wdrop.tests.{}.", uuid::Uuid::new_v4());
        let builds = [
            "com.yepyeel.wdrop.rust.dev",
            "com.yepyeel.wdrop.beta",
            "com.yepyeel.wdrop",
        ]
        .map(|bundle| {
            let mut store = KeychainCredentialStore::for_bundle(Some(bundle));
            assert_eq!(store.service, format!("{bundle}.classification"));
            // Scope every Security.framework operation to this run, even for release fixtures.
            store.service.insert_str(0, &prefix);
            Fixture(store)
        });
        for (index, Fixture(store)) in builds.iter().enumerate() {
            for (provider, account) in ACCOUNTS {
                assert!(store.read(provider).unwrap().is_none());
                store.save(provider, "initial-fixture").unwrap();
                assert!(store.read(provider).unwrap().as_deref() == Some("initial-fixture"));
                let replacement = format!("fixture-{index}-{account}");
                store.save(provider, &replacement).unwrap();
                assert!(
                    get_generic_password(&store.service, account).unwrap()
                        == replacement.as_bytes()
                );
            }
        }
        for (index, Fixture(store)) in builds.iter().enumerate() {
            for (provider, account) in ACCOUNTS {
                let expected = format!("fixture-{index}-{account}");
                assert!(store.read(provider).unwrap().as_deref() == Some(expected.as_str()));
                store.delete(provider).unwrap();
                store.delete(provider).unwrap();
                assert!(store.read(provider).unwrap().is_none());
            }
        }
    }
}
