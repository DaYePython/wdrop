use std::{ffi::OsString, io, path::Path};
use wdrop_platform_api::LoginItemStatus;
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_SET_VALUE},
};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVAL: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const POLICY: &str = r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";
const NAME: &str = "wdrop-rust-dev";

fn command(executable: &Path) -> io::Result<OsString> {
    if !executable.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "自启动需要绝对路径",
        ));
    }
    let mut value = OsString::from("\"");
    value.push(executable);
    value.push("\" --autostart");
    Ok(value)
}

fn optional<Value>(result: io::Result<Value>) -> io::Result<Option<Value>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn registered_status(restricted: bool, approval: Option<&[u8]>) -> LoginItemStatus {
    if restricted || matches!(approval.and_then(|bytes| bytes.first()), Some(3 | 7)) {
        LoginItemStatus::RequiresApproval
    } else {
        LoginItemStatus::Enabled
    }
}

fn read_status(user: &RegKey, expected: &OsString) -> io::Result<LoginItemStatus> {
    let registered = optional(
        user.open_subkey(RUN)
            .and_then(|key| key.get_value::<OsString, _>(NAME)),
    )?;
    if registered.as_ref() != Some(expected) {
        return Ok(LoginItemStatus::Disabled);
    }
    let approval = optional(
        user.open_subkey(APPROVAL)
            .and_then(|key| key.get_raw_value(NAME)),
    )?;
    let mut restricted = false;
    for hive in [user, &RegKey::predef(HKEY_LOCAL_MACHINE)] {
        restricted |= optional(
            hive.open_subkey(POLICY)
                .and_then(|key| key.get_value::<u32, _>("DisableCurrentUserRun")),
        )?
        .unwrap_or(0)
            != 0;
    }
    Ok(registered_status(
        restricted,
        approval.as_ref().map(|value| value.bytes.as_ref()),
    ))
}

pub fn login_item_status() -> LoginItemStatus {
    std::env::current_exe()
        .and_then(|path| command(&path))
        .and_then(|expected| read_status(&RegKey::predef(HKEY_CURRENT_USER), &expected))
        .unwrap_or(LoginItemStatus::Unavailable)
}

fn set_enabled(user: &RegKey, expected: &OsString, enabled: bool) -> io::Result<()> {
    if enabled {
        let (key, _) = user.create_subkey_with_flags(RUN, KEY_SET_VALUE)?;
        key.set_value(NAME, expected)?;
    } else {
        optional(
            user.open_subkey_with_flags(RUN, KEY_SET_VALUE)
                .and_then(|key| key.delete_value(NAME)),
        )?;
    }
    if read_status(user, expected)?.is_registered() != enabled {
        return Err(io::Error::other("登录启动设置回读失败"));
    }
    Ok(())
}

pub fn set_login_item_enabled(enabled: bool) -> Result<(), String> {
    std::env::current_exe()
        .and_then(|path| command(&path))
        .and_then(|expected| set_enabled(&RegKey::predef(HKEY_CURRENT_USER), &expected, enabled))
        .map_err(|error| error.to_string())
}

pub fn open_login_items_settings() {
    let _ = open::that("ms-settings:startupapps");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_the_absolute_path_and_marks_background_start() {
        let path = Path::new(r"C:\有空格 Program Files\wdrop.exe");
        assert_eq!(
            command(path).unwrap(),
            r#""C:\有空格 Program Files\wdrop.exe" --autostart"#
        );
        assert!(command(Path::new("wdrop.exe")).is_err());
    }

    #[test]
    fn settings_round_trip_only_changes_the_dev_value() {
        let root = RegKey::predef(HKEY_CURRENT_USER);
        let path = format!(r"Software\wdrop-rust-test-{}", std::process::id());
        let (sandbox, _) = root.create_subkey(&path).unwrap();
        let (run, _) = sandbox.create_subkey(RUN).unwrap();
        run.set_value("wdrop", &"preserved").unwrap();
        let expected = command(Path::new(r"C:\测试 路径\wdrop.exe")).unwrap();
        assert_eq!(
            read_status(&sandbox, &expected).unwrap(),
            LoginItemStatus::Disabled
        );
        set_enabled(&sandbox, &expected, true).unwrap();
        assert_eq!(run.get_value::<OsString, _>(NAME).unwrap(), expected);
        let moved = command(Path::new(r"D:\wdrop.exe")).unwrap();
        assert_eq!(
            read_status(&sandbox, &moved).unwrap(),
            LoginItemStatus::Disabled
        );
        set_enabled(&sandbox, &moved, true).unwrap();
        assert_eq!(run.get_value::<OsString, _>(NAME).unwrap(), moved);
        set_enabled(&sandbox, &moved, false).unwrap();
        set_enabled(&sandbox, &moved, false).unwrap();
        assert!(optional(run.get_raw_value(NAME)).unwrap().is_none());
        assert_eq!(run.get_value::<String, _>("wdrop").unwrap(), "preserved");
        root.delete_subkey_all(path).unwrap();
    }

    #[test]
    fn system_restrictions_do_not_remove_registration() {
        assert_eq!(registered_status(false, None), LoginItemStatus::Enabled);
        assert_eq!(
            registered_status(false, Some(&[2])),
            LoginItemStatus::Enabled
        );
        assert_eq!(
            registered_status(false, Some(&[3])),
            LoginItemStatus::RequiresApproval
        );
        assert_eq!(
            registered_status(true, None),
            LoginItemStatus::RequiresApproval
        );
    }
}
