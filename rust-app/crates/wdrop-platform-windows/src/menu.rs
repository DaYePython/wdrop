use super::{MenuAnchor, MenuEntry};
use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::ptr::null;
use windows_sys::Win32::{
    Foundation::{GetLastError, POINT},
    Graphics::Gdi::{
        ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    },
    UI::HiDpi::GetDpiForWindow,
    UI::Shell::{ABE_BOTTOM, ABM_GETTASKBARPOS, APPBARDATA, SHAppBarMessage},
    UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DestroyMenu, GetForegroundWindow, MF_CHECKED, MF_DISABLED,
        MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, PostMessageW, SetForegroundWindow,
        TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN,
        TrackPopupMenu, WM_NULL,
    },
};

const FIRST_COMMAND: u32 = 0x7000;

struct NativeMenu<T> {
    values: Vec<(u32, T)>,
    next_command: u32,
}

impl<T> NativeMenu<T> {
    fn new() -> Self {
        Self {
            values: Vec::new(),
            next_command: FIRST_COMMAND,
        }
    }

    fn command(&mut self, value: T) -> u32 {
        let command = self.next_command;
        self.next_command = self.next_command.saturating_add(1);
        self.values.push((command, value));
        command
    }

    fn take(&mut self, command: u32) -> Option<T> {
        self.values
            .iter()
            .position(|(id, _)| *id == command)
            .map(|index| self.values.swap_remove(index).1)
    }
}

fn last_error() -> String {
    format!("Win32 error {}", unsafe { GetLastError() })
}

fn encoded(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn confirm_cut(chinese: bool) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_TOPMOST, MB_YESNO, MessageBoxW,
    };
    let prompt = encoded(if chinese {
        "剪切会把原文件移入 wdrop 库，可从托盘菜单撤销。今后剪切时将直接移动。继续吗？"
    } else {
        "Cut moves the original files into the wdrop library. You can undo this from the tray menu. Future cuts will move files without asking. Continue?"
    });
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            prompt.as_ptr(),
            encoded("wdrop").as_ptr(),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING | MB_TOPMOST,
        ) == IDYES
    }
}

pub fn large_file_choice(chinese: bool, bytes: i64) -> wdrop_platform_api::LargeFileChoice {
    use wdrop_platform_api::LargeFileChoice;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IDNO, IDYES, MB_ICONQUESTION, MB_TOPMOST, MB_YESNOCANCEL, MessageBoxW,
    };
    let size = bytes as f64 / 1_048_576.;
    let prompt = if chinese {
        format!(
            "将这些文件（{size:.1} MB）复制到库吗？选择“否”只保留引用。删除原文件或断开磁盘后，引用将无法打开。"
        )
    } else {
        format!(
            "Copy these files ({size:.1} MB) into the library? Choose No to keep a reference. References stop working if the original is deleted or its disk is disconnected."
        )
    };
    match unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            encoded(&prompt).as_ptr(),
            encoded("wdrop").as_ptr(),
            MB_YESNOCANCEL | MB_ICONQUESTION | MB_TOPMOST,
        )
    } {
        IDYES => LargeFileChoice::Copy,
        IDNO => LargeFileChoice::Reference,
        _ => LargeFileChoice::Cancel,
    }
}

fn append<T>(
    menu: windows_sys::Win32::UI::WindowsAndMessaging::HMENU,
    entry: MenuEntry<T>,
    native: &mut NativeMenu<T>,
) -> Result<(), String> {
    match entry {
        MenuEntry::Separator => {
            let ok = unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, null()) };
            if ok == 0 { Err(last_error()) } else { Ok(()) }
        }
        MenuEntry::Section(title) => {
            append_label(menu, &title, MF_STRING | MF_DISABLED | MF_GRAYED, 0)
        }
        MenuEntry::Item(title, value, checked) => {
            let command = native.command(value);
            let flags = MF_STRING | if checked { MF_CHECKED } else { 0 };
            append_label(menu, &title, flags, command as usize)
        }
        MenuEntry::Submenu(title, entries) => {
            let submenu = unsafe { CreatePopupMenu() };
            if submenu.is_null() {
                return Err(last_error());
            }
            if let Err(error) = entries
                .into_iter()
                .try_for_each(|entry| append(submenu, entry, native))
            {
                unsafe {
                    DestroyMenu(submenu);
                }
                return Err(error);
            }
            let label = encoded(&title);
            let ok = unsafe {
                AppendMenuW(menu, MF_STRING | MF_POPUP, submenu as usize, label.as_ptr())
            };
            if ok == 0 {
                unsafe {
                    DestroyMenu(submenu);
                }
                Err(last_error())
            } else {
                Ok(())
            }
        }
    }
}

fn append_label(
    menu: windows_sys::Win32::UI::WindowsAndMessaging::HMENU,
    title: &str,
    flags: u32,
    command: usize,
) -> Result<(), String> {
    let label = encoded(title);
    let ok = unsafe { AppendMenuW(menu, flags, command, label.as_ptr()) };
    if ok == 0 { Err(last_error()) } else { Ok(()) }
}

fn show<T>(entries: Vec<MenuEntry<T>>, anchor: Option<MenuAnchor>) -> Option<T> {
    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return None;
    }
    let mut native = NativeMenu::new();
    if entries
        .into_iter()
        .try_for_each(|entry| append(menu, entry, &mut native))
        .is_err()
    {
        unsafe {
            DestroyMenu(menu);
        }
        return None;
    }

    let owner = anchor
        .map(|anchor| anchor.owner as windows_sys::Win32::Foundation::HWND)
        .unwrap_or_else(|| unsafe { GetForegroundWindow() });
    let (x, y, flags) = if let Some(anchor) = anchor {
        (
            anchor.x,
            anchor.y,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD,
        )
    } else {
        let mut point = POINT { x: 0, y: 0 };
        if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut point) } == 0 {
            unsafe {
                DestroyMenu(menu);
            }
            return None;
        }
        (
            point.x,
            point.y,
            TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD,
        )
    };
    unsafe {
        SetForegroundWindow(owner);
    }
    let selected = unsafe { TrackPopupMenu(menu, flags, x, y, 0, owner, null()) } as u32;
    unsafe {
        DestroyMenu(menu);
        if !owner.is_null() {
            PostMessageW(owner, WM_NULL, 0, 0);
        }
    }
    native.take(selected)
}

pub async fn popup<T: Send + 'static>(entries: Vec<MenuEntry<T>>) -> Option<T> {
    show(entries, None)
}

pub async fn popup_above<T: Send + 'static>(
    entries: Vec<MenuEntry<T>>,
    anchor: MenuAnchor,
) -> Option<T> {
    show(entries, Some(anchor))
}

pub fn menu_anchor(window: &Window, position: gpui::Point<gpui::Pixels>) -> Option<MenuAnchor> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return None;
    };
    let owner = handle.hwnd.get() as windows_sys::Win32::Foundation::HWND;
    let dpi = unsafe { GetDpiForWindow(owner) }.max(1) as f32;
    let mut point = POINT {
        x: (f32::from(position.x) * dpi / 96.).round() as i32,
        y: (f32::from(position.y) * dpi / 96.).round() as i32,
    };
    if unsafe { ClientToScreen(owner, &mut point) } == 0 {
        return None;
    }
    Some(MenuAnchor {
        owner: owner as usize,
        x: point.x,
        y: point.y,
    })
}

pub(super) fn sheet_monitor(
    logical_height: f32,
    dpi: u32,
    above_taskbar: bool,
) -> Result<(i32, i32, i32, i32), String> {
    let mut cursor = POINT { x: 0, y: 0 };
    if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut cursor) } == 0 {
        return Err(last_error());
    }
    let monitor = unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) };
    if monitor.is_null() {
        return Err(last_error());
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..unsafe { std::mem::zeroed() }
    };
    if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
        return Err(last_error());
    }
    let width = info.rcMonitor.right.saturating_sub(info.rcMonitor.left);
    let (top, bottom) = if above_taskbar {
        (info.rcWork.top, work_bottom(&info))
    } else {
        (info.rcMonitor.top, info.rcMonitor.bottom)
    };
    let height = sheet_height_pixels(logical_height, dpi, bottom - top);
    Ok((info.rcMonitor.left, bottom - height, width, height))
}

fn work_bottom(info: &MONITORINFO) -> i32 {
    let mut bottom = info.rcWork.bottom;
    let mut taskbar = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        ..Default::default()
    };
    let taskbar_known = unsafe { SHAppBarMessage(ABM_GETTASKBARPOS, &mut taskbar) } != 0;
    if taskbar_known
        && taskbar.uEdge == ABE_BOTTOM
        && taskbar.rc.left < info.rcMonitor.right
        && taskbar.rc.right > info.rcMonitor.left
        && taskbar.rc.top >= info.rcMonitor.top
        && taskbar.rc.bottom <= info.rcMonitor.bottom
    {
        bottom = bottom.min(taskbar.rc.top);
    }
    bottom
}

fn sheet_height_pixels(logical_height: f32, dpi: u32, monitor_height: i32) -> i32 {
    let requested = (logical_height * dpi as f32 / 96.).round() as i32;
    requested.clamp(1, monitor_height.max(1))
}

#[cfg(test)]
mod tests {
    use super::sheet_height_pixels;

    #[test]
    fn sheet_height_matches_swift_frame_at_monitor_dpi() {
        assert_eq!(sheet_height_pixels(316., 96, 1080), 316);
        assert_eq!(sheet_height_pixels(316., 120, 1080), 395);
        assert_eq!(sheet_height_pixels(316., 144, 1080), 474);
    }

    #[test]
    fn sheet_height_never_exceeds_the_target_monitor() {
        assert_eq!(sheet_height_pixels(316., 192, 500), 500);
    }
}
