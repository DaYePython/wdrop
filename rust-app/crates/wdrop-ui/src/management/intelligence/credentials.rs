use super::{Failure, Provider};
use wdrop_intelligence::{CredentialStore, SystemCredentialStore};

pub(super) fn store() -> &'static SystemCredentialStore {
    #[cfg(all(feature = "native-smoke", target_os = "macos"))]
    if super::Platform::smoke_preferences_isolated() {
        return SystemCredentialStore::shared_isolated();
    }
    #[cfg(test)]
    return SystemCredentialStore::shared_isolated();
    #[cfg(not(test))]
    {
        let bundle = wdrop_platform::Platform::bundle_identifier();
        SystemCredentialStore::shared_app(bundle.as_deref())
    }
}

pub(super) fn read(provider: Provider) -> Result<Option<String>, Failure> {
    store().read(provider)
}

pub(super) fn save(provider: Provider, key: &str) -> Result<(), Failure> {
    store().save(provider, key)
}

pub(super) fn delete(provider: Provider) -> Result<(), Failure> {
    store().delete(provider)
}

// The preferences suite and current Keychain service are shared across threads.
// Run each test that changes the app's credentials apart from other GPUI windows.
#[cfg(all(test, feature = "native-smoke", target_os = "macos"))]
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
