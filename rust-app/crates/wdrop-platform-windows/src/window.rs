use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::HiDpi::GetDpiForWindow,
    UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWL_STYLE, GetWindowLongW, HWND_TOPMOST, ICON_BIG, ICON_SMALL, SW_HIDE,
        SW_RESTORE, SW_SHOW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SendMessageW, SetForegroundWindow,
        SetWindowLongW, SetWindowPos, ShowWindow, WM_SETICON, WS_CAPTION, WS_EX_NOACTIVATE,
        WS_EX_TRANSPARENT, WS_POPUP,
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
    let icon = super::icons::application_icon();
    unsafe {
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icon as isize);
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, icon as isize);
    }
    position_popup(hwnd, std::ptr::null_mut(), height, None)?;
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }
    Ok(())
}

pub fn present_startup_notice(window: &Window, width: f32, height: f32) -> Result<(), String> {
    let hwnd = hwnd(window)?;
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        SetWindowLongW(hwnd, GWL_STYLE, ((style & !WS_CAPTION) | WS_POPUP) as i32);
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        SetWindowLongW(
            hwnd,
            GWL_EXSTYLE,
            (style | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT) as i32,
        );
    }
    position_popup(hwnd, HWND_TOPMOST, height, Some(width))
}

fn position_popup(
    hwnd: HWND,
    insert_after: HWND,
    height: f32,
    fixed_width: Option<f32>,
) -> Result<(), String> {
    let position = |dpi| {
        let (left, top, screen_width, height) = super::menu::sheet_monitor(height, dpi)?;
        let width = fixed_width.map_or(screen_width, |width| {
            (width * dpi as f32 / 96.).round() as i32
        });
        let left = left + (screen_width - width) / 2;
        if unsafe {
            SetWindowPos(
                hwnd,
                insert_after,
                left,
                top,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        } == 0
        {
            return Err(format!("无法定位窗口：{}", std::io::Error::last_os_error()));
        }
        Ok(())
    };
    let initial_dpi = unsafe { GetDpiForWindow(hwnd) }.max(1);
    position(initial_dpi)?;
    let target_dpi = unsafe { GetDpiForWindow(hwnd) }.max(1);
    if target_dpi != initial_dpi {
        position(target_dpi)?;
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
