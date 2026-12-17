use super::{Failure, Provider};
use keyring::{Entry, Error as KeyringError};
use std::sync::OnceLock;

const DEVELOPMENT_BUNDLE: &str = "com.yepyeel.wdrop.rust.dev";

pub(super) struct KeychainCredentialStore {
    service: String,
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
            APP.get_or_init(|| Self::for_bundle(bundle_identifier().as_deref()))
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
        }
    }

    fn entry(&self, provider: Provider) -> Result<Entry, Failure> {
        Entry::new(&self.service, provider.account()).map_err(|_| Failure::Keychain)
    }

    pub(super) fn read(&self, provider: Provider) -> Result<Option<String>, Failure> {
        match self.entry(provider)?.get_password() {
            Ok(key) => Ok(Some(key).filter(|value| !value.trim().is_empty())),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(_) => Err(Failure::Keychain),
        }
    }

    pub(super) fn save(&self, provider: Provider, key: &str) -> Result<(), Failure> {
        let key = key.trim();
        if key.is_empty() {
            return Err(Failure::MissingKey);
        }
        self.entry(provider)?
            .set_password(key)
            .map_err(|_| Failure::KeychainSave)
    }

    pub(super) fn delete(&self, provider: Provider) -> Result<(), Failure> {
        match self.entry(provider)?.delete_credential() {
            Ok(()) => Ok(()),
            Err(KeyringError::NoEntry) => Ok(()),
            Err(_) => Err(Failure::Keychain),
        }
    }
}

#[cfg(target_os = "macos")]
#[cfg(not(test))]
fn bundle_identifier() -> Option<String> {
    objc2_foundation::NSBundle::mainBundle()
        .bundleIdentifier()
        .map(|id| id.to_string())
}

#[cfg(not(target_os = "macos"))]
#[cfg(not(test))]
fn bundle_identifier() -> Option<String> {
    None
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
    fn empty_keys_are_rejected_without_touching_the_store() {
        let provider = Provider::Jev;
        let fixture = Fixture(KeychainCredentialStore::for_bundle(Some(&format!(
            "wdrop.tests.{}",
            uuid::Uuid::new_v4()
        ))));
        let store = &fixture.0;
        let value = uuid::Uuid::new_v4().to_string();
        store.save(provider, &value).unwrap();
        assert_eq!(store.save(provider, "   "), Err(Failure::MissingKey));
        assert!(store.read(provider).unwrap().as_ref() == Some(&value));
        store.delete(provider).unwrap();
        assert!(store.read(provider).unwrap().is_none());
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
                if let Ok(entry) = Entry::new(&self.0.service, account) {
                    let _ = entry.delete_credential();
                }
            }
        }
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "windows"))]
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
                assert_eq!(
                    Entry::new(&store.service, account)
                        .unwrap()
                        .get_password()
                        .unwrap(),
                    replacement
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
