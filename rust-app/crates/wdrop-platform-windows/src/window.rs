use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::HiDpi::GetDpiForWindow,
    UI::WindowsAndMessaging::{
        ICON_BIG, ICON_SMALL, SW_HIDE, SW_RESTORE, SW_SHOW, SWP_NOACTIVATE, SWP_SHOWWINDOW,
        SendMessageW, SetForegroundWindow, SetWindowPos, ShowWindow, WM_SETICON,
    },
};

fn hwnd(window: &Window) -> Result<HWND, String> {
    let handle = HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?;
    match handle.as_raw() {
        RawWindowHandle::Win32(handle) => Ok(handle.hwnd.get() as HWND),
        handle => Err(format!("Expected a Win32 window handle, got {handle:?}")),
    }
}

fn show(window: &Window, command: i32) -> Result<(), String> {
    let hwnd = hwnd(window)?;
    let icon = super::icons::application_icon();
    unsafe {
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icon as isize);
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, icon as isize);
        ShowWindow(hwnd, command);
        SetForegroundWindow(hwnd);
    }
    Ok(())
}

pub fn show_sheet(window: &Window, height: f32) -> Result<(), String> {
    let hwnd = hwnd(window)?;
    let initial_dpi = unsafe { GetDpiForWindow(hwnd) }.max(1);
    let (left, top, width, physical_height) = super::menu::sheet_monitor(height, initial_dpi)?;
    let icon = super::icons::application_icon();
    unsafe {
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icon as isize);
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, icon as isize);
        if SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            left,
            top,
            width,
            physical_height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        ) == 0
        {
            return Err(format!(
                "Could not position Sheet window: {}",
                std::io::Error::last_os_error()
            ));
        }
        let target_dpi = GetDpiForWindow(hwnd).max(1);
        if target_dpi != initial_dpi {
            let (left, top, width, height) = super::menu::sheet_monitor(height, target_dpi)?;
            if SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                left,
                top,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            ) == 0
            {
                return Err(format!(
                    "Could not resize Sheet for monitor DPI: {}",
                    std::io::Error::last_os_error()
                ));
            }
        }
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }
    Ok(())
}

pub fn hide_sheet(window: &Window) -> Result<(), String> {
    let hwnd = hwnd(window)?;
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
    }
    Ok(())
}

pub fn present_manager(window: &Window) {
    if let Err(error) = show(window, SW_RESTORE) {
        eprintln!("Could not present management window: {error}");
    }
}
