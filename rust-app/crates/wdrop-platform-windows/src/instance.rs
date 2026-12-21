use std::io;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
    System::Threading::CreateMutexW,
};

pub fn acquire_instance() -> io::Result<Option<OwnedHandle>> {
    acquire_named_mutex(r"Local\wdrop.Desktop")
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
