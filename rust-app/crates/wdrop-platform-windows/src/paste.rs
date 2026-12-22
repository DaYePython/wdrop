//! Synthesises Ctrl+V into the window that was foreground before the sheet.

use windows_sys::Win32::{
    Foundation::HWND,
    UI::{
        Input::KeyboardAndMouse::{
            INPUT, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, MapVirtualKeyW, SendInput,
            VIRTUAL_KEY, VK_CONTROL, VK_V,
        },
        WindowsAndMessaging::{GetForegroundWindow, IsWindow, SetForegroundWindow},
    },
};

fn keyboard_input(key: VIRTUAL_KEY, flags: u32) -> INPUT {
    let mut input: INPUT = unsafe { std::mem::zeroed() };
    input.r#type = INPUT_KEYBOARD;
    input.Anonymous.ki = KEYBDINPUT {
        wVk: key,
        wScan: unsafe { MapVirtualKeyW(key as u32, 0) } as u16,
        dwFlags: flags,
        time: 0,
        dwExtraInfo: 0,
    };
    input
}

/// Sends Ctrl+V to `target` when it is the foreground window (or can be made
/// foreground). Returns false when the input could not be delivered, for
/// example because the target is elevated and UIPI blocks synthetic input.
pub fn send_paste(target: isize) -> bool {
    let target = target as HWND;
    if target.is_null() {
        return false;
    }
    unsafe {
        if IsWindow(target) == 0 {
            return false;
        }
        if GetForegroundWindow() != target {
            if SetForegroundWindow(target) == 0 || GetForegroundWindow() != target {
                return false;
            }
        }
        let inputs = [
            keyboard_input(VK_CONTROL, 0),
            keyboard_input(VK_V, 0),
            keyboard_input(VK_V, KEYEVENTF_KEYUP),
            keyboard_input(VK_CONTROL, KEYEVENTF_KEYUP),
        ];
        let sent = SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
        sent == inputs.len() as u32
    }
}
