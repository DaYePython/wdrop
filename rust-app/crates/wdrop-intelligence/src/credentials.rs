use crate::{Failure, Provider};
#[cfg(not(target_os = "macos"))]
use keyring::{Entry, Error as KeyringError};
#[cfg(target_os = "macos")]
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
};

#[cfg(target_os = "macos")]
const ITEM_NOT_FOUND: i32 = -25300;
const DEVELOPMENT_BUNDLE: &str = "com.yepyeel.wdrop.rust.dev";

pub trait CredentialStore: Send + Sync {
    fn read(&self, provider: Provider) -> Result<Option<String>, Failure>;
    fn save(&self, provider: Provider, key: &str) -> Result<(), Failure>;
    fn delete(&self, provider: Provider) -> Result<(), Failure>;
}

/// System credential manager store (`Security.framework` on macOS, Windows Credential Manager
/// on Windows, D-Bus Secret Service on Linux) with in-memory positive caching so batch
/// classification queues never hit synchronous OS credential IPC per item.
pub struct SystemCredentialStore {
    service: String,
    cache: Mutex<HashMap<Provider, String>>,
    #[cfg(test)]
    denial: Option<i32>,
}

impl SystemCredentialStore {
    pub fn for_bundle(bundle: Option<&str>) -> Self {
        let bundle = bundle
            .filter(|id| !id.is_empty())
            .unwrap_or(DEVELOPMENT_BUNDLE);
        Self {
            service: format!("{bundle}.classification"),
            cache: Mutex::new(HashMap::new()),
            #[cfg(test)]
            denial: None,
        }
    }

    pub fn isolated_for_test() -> Self {
        Self::for_bundle(Some(&format!("wdrop.tests.{}", uuid::Uuid::new_v4())))
    }

    pub fn shared_app(bundle: Option<&str>) -> &'static Self {
        static APP: OnceLock<SystemCredentialStore> = OnceLock::new();
        APP.get_or_init(|| Self::for_bundle(bundle))
    }

    pub fn shared_isolated() -> &'static Self {
        static FIXTURE: OnceLock<SystemCredentialStore> = OnceLock::new();
        FIXTURE.get_or_init(Self::isolated_for_test)
    }

    pub fn service_name(&self) -> &str {
        &self.service
    }

    pub fn clear_cache(&self) {
        self.cache.lock().unwrap().clear();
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
    fn read_native(&self, provider: Provider) -> Result<Option<String>, Failure> {
        match self.access(provider, get_generic_password) {
            Ok(bytes) => String::from_utf8(bytes)
                .map(|key| Some(key).filter(|value| !value.trim().is_empty()))
                .map_err(|_| Failure::Keychain),
            Err(err) if err.code() == ITEM_NOT_FOUND => Ok(None),
            Err(_) => Err(Failure::Keychain),
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn read_native(&self, provider: Provider) -> Result<Option<String>, Failure> {
        match self.entry(provider, Failure::Keychain)?.get_password() {
            Ok(key) => Ok(Some(key).filter(|value| !value.trim().is_empty())),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(_) => Err(Failure::Keychain),
        }
    }

    #[cfg(target_os = "macos")]
    fn save_native(&self, provider: Provider, key: &str) -> Result<(), Failure> {
        self.access(provider, |service, account| {
            set_generic_password(service, account, key.as_bytes())
        })
        .map_err(|_| Failure::KeychainSave)
    }

    #[cfg(not(target_os = "macos"))]
    fn save_native(&self, provider: Provider, key: &str) -> Result<(), Failure> {
        self.entry(provider, Failure::KeychainSave)?
            .set_password(key)
            .map_err(|_| Failure::KeychainSave)
    }

    #[cfg(target_os = "macos")]
    fn delete_native(&self, provider: Provider) -> Result<(), Failure> {
        match self.access(provider, delete_generic_password) {
            Ok(()) => Ok(()),
            Err(err) if err.code() == ITEM_NOT_FOUND => Ok(()),
            Err(_) => Err(Failure::Keychain),
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn delete_native(&self, provider: Provider) -> Result<(), Failure> {
        match self.entry(provider, Failure::Keychain)?.delete_credential() {
            Ok(()) => Ok(()),
            Err(KeyringError::NoEntry) => Ok(()),
            Err(_) => Err(Failure::Keychain),
        }
    }
}

impl CredentialStore for SystemCredentialStore {
    fn read(&self, provider: Provider) -> Result<Option<String>, Failure> {
        let mut cache = self.cache.lock().unwrap();
        if let Some(cached) = cache.get(&provider) {
            return Ok(Some(cached.clone()));
        }
        let key = self.read_native(provider)?.map(|key| key.trim().to_owned());
        if let Some(value) = &key {
            cache.insert(provider, value.clone());
        }
        Ok(key)
    }

    fn save(&self, provider: Provider, key: &str) -> Result<(), Failure> {
        let key = key.trim();
        if key.is_empty() {
            return Err(Failure::MissingKey);
        }
        let mut cache = self.cache.lock().unwrap();
        self.save_native(provider, key)?;
        cache.insert(provider, key.to_owned());
        Ok(())
    }

    fn delete(&self, provider: Provider) -> Result<(), Failure> {
        let mut cache = self.cache.lock().unwrap();
        self.delete_native(provider)?;
        cache.remove(&provider);
        Ok(())
    }
}

/// Formats a non-empty API key for UI display, masking all characters except the last 4 (`••••1234`),
/// or `•••` when the key is 4 characters or shorter (matching Swift `APIKeyStore.masked`).
pub fn mask_api_key(key: &str) -> String {
    let trimmed = key.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 4 {
        "•••".to_owned()
    } else {
        let suffix: String = chars[chars.len() - 4..].iter().collect();
        format!("••••{suffix}")
    }
}

#[derive(Default)]
pub struct MemoryCredentialStore {
    keys: Mutex<HashMap<Provider, String>>,
}

impl MemoryCredentialStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl CredentialStore for MemoryCredentialStore {
    fn read(&self, provider: Provider) -> Result<Option<String>, Failure> {
        Ok(self.keys.lock().unwrap().get(&provider).cloned())
    }

    fn save(&self, provider: Provider, key: &str) -> Result<(), Failure> {
        let trimmed = key.trim();
        if trimmed.is_empty() {
            return Err(Failure::MissingKey);
        }
        self.keys
            .lock()
            .unwrap()
            .insert(provider, trimmed.to_owned());
        Ok(())
    }

    fn delete(&self, provider: Provider) -> Result<(), Failure> {
        self.keys.lock().unwrap().remove(&provider);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_api_keys_and_rejects_blank_saves() {
        assert_eq!(mask_api_key("short"[..4].as_ref()), "•••");
        assert_eq!(mask_api_key("sk-test-12345678"), "••••5678");

        let store = MemoryCredentialStore::new();
        assert_eq!(store.save(Provider::Jev, "   "), Err(Failure::MissingKey));
        store.save(Provider::Jev, "  sk-live-9876 ").unwrap();
        assert_eq!(
            store.read(Provider::Jev).unwrap().as_deref(),
            Some("sk-live-9876")
        );
        store.delete(Provider::Jev).unwrap();
        assert_eq!(store.read(Provider::Jev).unwrap(), None);
    }
    #[test]
    fn denied_keychain_operations_preserve_the_previous_key() {
        let provider = Provider::Jev;
        let mut fixture = Fixture(SystemCredentialStore::for_bundle(Some(&format!(
            "wdrop.tests.{}",
            uuid::Uuid::new_v4()
        ))));
        let store = &mut fixture.0;
        let value = uuid::Uuid::new_v4().to_string();
        store.save(provider, &value).unwrap();
        for code in [-25293, -25308, -128] {
            store.clear_cache();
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
            store.clear_cache();
            assert!(store.read(provider).unwrap().as_ref() == Some(&value));
        }
        assert_eq!(store.save(provider, "   "), Err(Failure::MissingKey));
        assert!(store.read(provider).unwrap().as_ref() == Some(&value));
        store.delete(provider).unwrap();
        assert!(store.read(provider).unwrap().is_none());
    }

    const ACCOUNTS: [(Provider, &str); 6] = [
        (Provider::Jev, "typeSafe"),
        (Provider::Decisions, "openAI"),
        (Provider::Anthropic, "generalModel.anthropic"),
        (Provider::Chat, "generalModel.openAI"),
        (Provider::Responses, "generalModel.responses"),
        (Provider::ResponsesClassifier, "classification.responses"),
    ];

    struct Fixture(SystemCredentialStore);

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
            let mut store = SystemCredentialStore::for_bundle(Some(bundle));
            assert_eq!(store.service, format!("{bundle}.classification"));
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
                store.clear_cache();
                let expected = format!("fixture-{index}-{account}");
                assert!(store.read(provider).unwrap().as_deref() == Some(expected.as_str()));
                store.delete(provider).unwrap();
                store.delete(provider).unwrap();
                assert!(store.read(provider).unwrap().is_none());
            }
        }
    }
}
