use super::{Failure, Provider};
#[cfg(not(target_os = "macos"))]
use keyring::{Entry, Error as KeyringError};
#[cfg(target_os = "macos")]
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};
use std::sync::OnceLock;

#[cfg(target_os = "macos")]
const ITEM_NOT_FOUND: i32 = -25300; // errSecItemNotFound
const DEVELOPMENT_BUNDLE: &str = "com.yepyeel.wdrop.rust.dev";

pub(super) struct KeychainCredentialStore {
    service: String,
    #[cfg(test)]
    denial: Option<i32>,
}

impl KeychainCredentialStore {
    pub(super) fn current() -> &'static Self {
        // A smoke session can start after the normal preferences have been opened.
        #[cfg(all(feature = "native-smoke", target_os = "macos"))]
        if super::Platform::smoke_preferences_isolated() {
            return Self::isolated();
        }
        #[cfg(test)]
        return Self::isolated();
        #[cfg(not(test))]
        {
            static APP: OnceLock<KeychainCredentialStore> = OnceLock::new();
            APP.get_or_init(|| Self::for_bundle(Platform::bundle_identifier().as_deref()))
        }
    }

    #[cfg(any(test, all(feature = "native-smoke", target_os = "macos")))]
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

    #[cfg(target_os = "macos")]
    fn access<T>(
        &self,
        provider: Provider,
        operation: impl FnOnce(&str, &str) -> security_framework::base::Result<T>,
    ) -> security_framework::base::Result<T> {
        #[cfg(test)]
        if let Some(code) = self.denial {
            return Err(security_framework::base::Error::from_code(code));
        }
        operation(&self.service, provider.account())
    }

    #[cfg(not(target_os = "macos"))]
    fn entry(&self, provider: Provider, failure: Failure) -> Result<Entry, Failure> {
        #[cfg(test)]
        if self.denial.is_some() {
            return Err(failure);
        }
        Entry::new(&self.service, provider.account()).map_err(|_| failure)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn read(&self, provider: Provider) -> Result<Option<String>, Failure> {
        match self.access(provider, get_generic_password) {
            Ok(bytes) => String::from_utf8(bytes)
                .map(|key| Some(key).filter(|value| !value.trim().is_empty()))
                .map_err(|_| Failure::Keychain),
            Err(err) if err.code() == ITEM_NOT_FOUND => Ok(None),
            Err(_) => Err(Failure::Keychain),
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) fn read(&self, provider: Provider) -> Result<Option<String>, Failure> {
        match self.entry(provider, Failure::Keychain)?.get_password() {
            Ok(key) => Ok(Some(key).filter(|value| !value.trim().is_empty())),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(_) => Err(Failure::Keychain),
        }
    }

    #[cfg(target_os = "macos")]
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

    #[cfg(not(target_os = "macos"))]
    pub(super) fn save(&self, provider: Provider, key: &str) -> Result<(), Failure> {
        let key = key.trim();
        if key.is_empty() {
            return Err(Failure::MissingKey);
        }
        self.entry(provider, Failure::KeychainSave)?
            .set_password(key)
            .map_err(|_| Failure::KeychainSave)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn delete(&self, provider: Provider) -> Result<(), Failure> {
        match self.access(provider, delete_generic_password) {
            Ok(()) => Ok(()),
            Err(err) if err.code() == ITEM_NOT_FOUND => Ok(()),
            Err(_) => Err(Failure::Keychain),
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) fn delete(&self, provider: Provider) -> Result<(), Failure> {
        match self.entry(provider, Failure::Keychain)?.delete_credential() {
            Ok(()) => Ok(()),
            Err(KeyringError::NoEntry) => Ok(()),
            Err(_) => Err(Failure::Keychain),
        }
    }
}

#[cfg(not(test))]
use wdrop_platform::Platform;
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
            store.denial = Some(code);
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
                #[cfg(target_os = "macos")]
                let _ = delete_generic_password(&self.0.service, account);
                #[cfg(not(target_os = "macos"))]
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
                #[cfg(target_os = "macos")]
                assert_eq!(
                    get_generic_password(&store.service, account).unwrap(),
                    replacement.as_bytes()
                );
                #[cfg(not(target_os = "macos"))]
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
