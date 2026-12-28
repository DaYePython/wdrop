use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::atomic::{AtomicIsize, Ordering};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::ClientToScreen,
    UI::HiDpi::GetDpiForWindow,
    UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWL_STYLE, GetClientRect, GetForegroundWindow, GetWindowLongW, GetWindowRect,
        HWND_TOPMOST, ICON_BIG, ICON_SMALL, IsWindow, IsWindowVisible, SW_HIDE, SW_RESTORE,
        SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_SHOWWINDOW, SendMessageW,
        SetForegroundWindow, SetWindowLongW, SetWindowPos, ShowWindow, WM_SETICON, WS_CAPTION,
        WS_EX_NOACTIVATE, WS_EX_TRANSPARENT, WS_POPUP,
    },
};

/// Window that was foreground before the sheet took focus, so pasting and
/// dismissing can hand focus back to it.
static PREVIOUS_FOREGROUND: AtomicIsize = AtomicIsize::new(0);

pub fn previous_foreground() -> Option<isize> {
    let value = PREVIOUS_FOREGROUND.load(Ordering::Relaxed);
    (value != 0).then_some(value)
}

pub fn restore_foreground() -> bool {
    let value = PREVIOUS_FOREGROUND.swap(0, Ordering::Relaxed);
    if value == 0 {
        return false;
    }
    let hwnd = value as HWND;
    unsafe {
        if IsWindow(hwnd) == 0 || IsWindowVisible(hwnd) == 0 {
            return false;
        }
        if GetForegroundWindow() == hwnd {
            return true;
        }
        SetForegroundWindow(hwnd) != 0
    }
}

pub fn native_hwnd(window: &Window) -> Result<HWND, String> {
    let handle = HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?;
    match handle.as_raw() {
        RawWindowHandle::Win32(handle) => Ok(handle.hwnd.get() as HWND),
        handle => Err(format!("Expected a Win32 window handle, got {handle:?}")),
    }
}

fn show(window: &Window, command: i32) -> Result<(), String> {
    let hwnd = native_hwnd(window)?;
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
    prepare_sheet(window, height, true)?()
}

pub fn prepare_sheet(
    window: &Window,
    height: f32,
    activate: bool,
) -> Result<impl FnOnce() -> Result<(), String> + use<>, String> {
    let hwnd = native_hwnd(window)?;
    Ok(move || {
        let icon = super::icons::application_icon();
        unsafe {
            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            SetWindowLongW(hwnd, GWL_STYLE, ((style & !WS_CAPTION) | WS_POPUP) as i32);
            let extended = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            SetWindowLongW(
                hwnd,
                GWL_EXSTYLE,
                (extended & !(WS_EX_TRANSPARENT | WS_EX_NOACTIVATE)) as i32,
            );
            SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icon as isize);
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, icon as isize);
        }
        position_popup(hwnd, height, None)?;
        if activate {
            unsafe {
                let foreground = GetForegroundWindow();
                if !foreground.is_null() && foreground != hwnd {
                    PREVIOUS_FOREGROUND.store(foreground as isize, Ordering::Relaxed);
                }
                SetForegroundWindow(hwnd);
            }
        } else {
            PREVIOUS_FOREGROUND.store(0, Ordering::Relaxed);
        }
        Ok(())
    })
}

pub fn present_startup_notice(window: &Window, width: f32, height: f32) -> Result<(), String> {
    let hwnd = native_hwnd(window)?;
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
    position_popup(hwnd, height, Some(width))
}

fn position_popup(hwnd: HWND, height: f32, fixed_width: Option<f32>) -> Result<(), String> {
    let position = |dpi| {
        let (left, top, screen_width, height) =
            super::menu::sheet_monitor(height, dpi, fixed_width.is_some())?;
        let width = fixed_width.map_or(screen_width, |width| {
            (width * dpi as f32 / 96.).round() as i32
        });
        let mut outer = RECT::default();
        let mut client = RECT::default();
        let mut origin = POINT::default();
        if unsafe { GetWindowRect(hwnd, &mut outer) } == 0
            || unsafe { GetClientRect(hwnd, &mut client) } == 0
            || unsafe { ClientToScreen(hwnd, &mut origin) } == 0
        {
            return Err(format!(
                "无法读取窗口位置：{}",
                std::io::Error::last_os_error()
            ));
        }
        let left = left + (screen_width - width) / 2;
        if unsafe {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                left - (origin.x - outer.left),
                top - (origin.y - outer.top),
                width + (outer.right - outer.left - client.right),
                height + (outer.bottom - outer.top - client.bottom),
                SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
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

pub fn begin_sheet_dismissal(window: &Window) -> Result<(), String> {
    let hwnd = native_hwnd(window)?;
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        SetWindowLongW(
            hwnd,
            GWL_EXSTYLE,
            (style | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE) as i32,
        );
        // Only hand focus back when the sheet itself is still foreground: when
        // the sheet hides because the user activated another window, that
        // window must keep focus.
        if GetForegroundWindow() == hwnd {
            restore_foreground();
        }
    }
    Ok(())
}

pub fn hide_sheet(window: &Window) -> Result<(), String> {
    begin_sheet_dismissal(window)?;
    finish_sheet_dismissal(window)
}

pub fn finish_sheet_dismissal(window: &Window) -> Result<(), String> {
    let hwnd = native_hwnd(window)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, Application, Empty, WindowKind, WindowOptions};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, WS_EX_TOPMOST};

    #[test]
    #[ignore = "需要交互式 Windows 桌面和 GPU"]
    fn drop_sheet_fills_the_monitor_above_other_windows_without_activation() {
        let (results, received) = std::sync::mpsc::channel();
        Application::new().run(move |cx| {
            let handle = cx.open_window(WindowOptions {
                kind: WindowKind::PopUp, titlebar: None, show: false, focus: false,
                is_movable: false, is_resizable: false, is_minimizable: false,
                ..Default::default()
            }, |_, cx| cx.new(|_| Empty)).unwrap();
            cx.spawn(async move |cx| {
                for height in [316., 280., 362.] {
                    let foreground = unsafe { GetForegroundWindow() };
                    let show = handle.update(cx, |_, window, _| prepare_sheet(window, height, false).unwrap()).unwrap();
                    show().unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(160)).await;
                    handle.update(cx, |_, window, _| {
                        let hwnd = native_hwnd(window).unwrap();
                        let dpi = unsafe { GetDpiForWindow(hwnd) };
                        let expected = crate::menu::sheet_monitor(height, dpi, false).unwrap();
                        let mut rect = RECT::default();
                        let mut origin = POINT::default();
                        unsafe {
                            GetClientRect(hwnd, &mut rect);
                            ClientToScreen(hwnd, &mut origin);
                        }
                        let topmost = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST != 0;
                        let kept_focus = foreground == unsafe { GetForegroundWindow() };
                        let viewport = window.viewport_size();
                        let scale = window.scale_factor();
                        let rendered = ((f32::from(viewport.width) * scale).round() as i32, (f32::from(viewport.height) * scale).round() as i32);
                        let client = (origin.x, origin.y, rect.right, rect.bottom);
                        println!("dpi={dpi} client={client:?} expected={expected:?} rendered={rendered:?} topmost={topmost} focus={kept_focus}");
                        results.send((client, expected, rendered, topmost, kept_focus)).unwrap();
                        hide_sheet(window).unwrap();
                    }).unwrap();
                }
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        let measurements: Vec<_> = received.try_iter().collect();
        assert_eq!(measurements.len(), 3);
        for (client, expected, rendered, topmost, kept_focus) in measurements {
            assert_eq!(client, expected);
            assert_eq!(rendered, (expected.2, expected.3));
            assert!(topmost && kept_focus);
        }
    }
}
