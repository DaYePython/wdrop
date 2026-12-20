use super::{Failure, Platform, Provider};

const KEY_PREFIX: &str = "ai.credentials.";

fn preference_key(provider: Provider) -> String {
    format!("{KEY_PREFIX}{}", provider.account())
}

/// Stores model credentials in the Rust app's own preferences domain.
///
/// This deliberately avoids macOS Keychain access. The development bundle's
/// Keychain ACL can require the login password whenever the model settings page
/// is opened, even when the user only wants to inspect configuration.
pub(super) fn read(provider: Provider) -> Result<Option<String>, Failure> {
    let key = Platform::preference_string(&preference_key(provider), "");
    Ok((!key.trim().is_empty()).then_some(key))
}

pub(super) fn save(provider: Provider, key: &str) -> Result<(), Failure> {
    let key = key.trim();
    if key.is_empty() {
        return Err(Failure::MissingKey);
    }
    Platform::set_preference_string(&preference_key(provider), key);
    Platform::sync_preferences();
    Ok(())
}

pub(super) fn delete(provider: Provider) -> Result<(), Failure> {
    Platform::remove_preference(&preference_key(provider));
    Platform::sync_preferences();
    Ok(())
}

// The preferences suite is shared across threads. Run each test that changes
// credentials apart from other GPUI windows.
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
