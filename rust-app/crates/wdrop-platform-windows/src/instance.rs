use std::{
    io,
    os::windows::{
        ffi::OsStrExt,
        io::{FromRawHandle, OwnedHandle},
    },
};
use wdrop_domain::Zone;
use wdrop_platform_api::SendToRequest;
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
    System::{DataExchange::COPYDATASTRUCT, Threading::CreateMutexW},
    UI::WindowsAndMessaging::{FindWindowW, SendMessageW, WM_COPYDATA},
};

pub(crate) const TRAY_CLASS_NAME: &[u16] = &[
    87, 100, 114, 111, 112, 78, 97, 116, 105, 118, 101, 84, 114, 97, 121, 0,
];
const SEND_TO_COPYDATA: usize = 0x5744_524f;

pub fn acquire_instance() -> io::Result<Option<OwnedHandle>> {
    const NAME: &str = r"Local\wdrop.Desktop";
    // The replacement can reach main before the old process releases its mutex.
    if std::env::var_os("WDROP_UPDATE_RESTART").is_some() {
        for _ in 0..100 {
            if let Some(instance) = acquire_named_mutex(NAME)? {
                return Ok(Some(instance));
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    acquire_named_mutex(NAME)
}

pub fn forward_send_to(request: &SendToRequest) -> bool {
    let mut payload = Vec::new();
    payload.extend(
        if request.zone == Zone::Library {
            "library"
        } else {
            "shelf"
        }
        .encode_utf16(),
    );
    payload.push(0);
    for path in &request.paths {
        payload.extend(path.as_os_str().encode_wide());
        payload.push(0);
    }
    let data = COPYDATASTRUCT {
        dwData: SEND_TO_COPYDATA,
        cbData: (payload.len() * 2) as u32,
        lpData: payload.as_mut_ptr().cast(),
    };
    for _ in 0..30 {
        let hwnd = unsafe { FindWindowW(TRAY_CLASS_NAME.as_ptr(), std::ptr::null()) };
        if !hwnd.is_null()
            && unsafe {
                SendMessageW(
                    hwnd,
                    WM_COPYDATA,
                    0,
                    (&data as *const COPYDATASTRUCT).cast::<core::ffi::c_void>() as isize,
                ) != 0
            }
        {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    false
}

pub fn install_send_to_entries() {
    let Some(app_data) = std::env::var_os("APPDATA") else {
        return;
    };
    let directory = std::path::PathBuf::from(app_data)
        .join("Microsoft")
        .join("Windows")
        .join("SendTo");
    let Ok(executable) = std::env::current_exe() else {
        return;
    };
    let executable = executable.to_string_lossy().replace('%', "%%");
    let _ = std::fs::create_dir_all(&directory);
    for (name, zone) in [
        ("wdrop - Add to Shelf.cmd", "shelf"),
        ("wdrop - Pin to Library.cmd", "library"),
    ] {
        let path = directory.join(name);
        let content = format!("@echo off\r\nstart \"\" \"{executable}\" --send-to {zone} %*\r\n");
        let _ = std::fs::write(path, content);
    }
}

fn acquire_named_mutex(name: &str) -> io::Result<Option<OwnedHandle>> {
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let already_running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let mutex = unsafe { OwnedHandle::from_raw_handle(handle) };
    Ok((!already_running).then_some(mutex))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_is_exclusive_until_the_owner_exits() {
        let name = format!(r"Local\wdrop.test.{}", std::process::id());
        let first = acquire_named_mutex(&name).unwrap().unwrap();
        assert!(acquire_named_mutex(&name).unwrap().is_none());
        drop(first);
        assert!(acquire_named_mutex(&name).unwrap().is_some());
    }
}
