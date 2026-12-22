//! Blocking Win32 modal dialogs for the desktop shell.
//!
//! These run a small message loop on the calling thread, so callers dispatch
//! them onto a worker thread and await the result asynchronously.

use std::{
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
    sync::{
        Once,
        atomic::{AtomicBool, Ordering},
    },
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{
        CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLOR_WINDOW, CreateFontW, DEFAULT_CHARSET,
        DEFAULT_PITCH, DeleteObject, FF_DONTCARE, FW_NORMAL, GetSysColorBrush, OUT_DEFAULT_PRECIS,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::Dialogs::{
            GetOpenFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST,
            OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
        },
        HiDpi::GetDpiForSystem,
        Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN},
        WindowsAndMessaging::{
            AdjustWindowRectEx, BN_CLICKED, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, BringWindowToTop,
            CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
            ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE, ES_NOHIDESEL, ES_PASSWORD, ES_WANTRETURN,
            GWLP_USERDATA, GWLP_WNDPROC, GetForegroundWindow, GetMessageW, GetParent,
            GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW,
            GetWindowTextW, HMENU, IDC_ARROW, IDCANCEL, IDOK, IsDialogMessageW, IsWindowVisible,
            LoadCursorW, MSG, PostMessageW, PostQuitMessage, RegisterClassExW, SM_CXSCREEN,
            SM_CYSCREEN, SW_SHOW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW, ShowWindow,
            TranslateMessage, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_KEYDOWN, WM_SETFONT,
            WNDCLASSEXW, WNDPROC, WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_CONTROLPARENT,
            WS_EX_DLGMODALFRAME, WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
            WS_VSCROLL,
        },
    },
};

const CLASS_NAME: &str = "WdropDialog";
const SS_NOPREFIX: u32 = 0x0080;
const BUTTON_CHOICE_COPY: u32 = 3;
const BUTTON_CHOICE_KEEP: u32 = 4;

static REGISTERED: AtomicBool = AtomicBool::new(false);

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn ensure_class() -> bool {
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| unsafe {
        let instance = GetModuleHandleW(null());
        let class = wide(CLASS_NAME);
        let window_class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(dialog_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: null_mut(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: GetSysColorBrush(COLOR_WINDOW),
            lpszMenuName: null(),
            lpszClassName: class.as_ptr(),
            hIconSm: null_mut(),
        };
        REGISTERED.store(RegisterClassExW(&window_class) != 0, Ordering::Relaxed);
    });
    REGISTERED.load(Ordering::Relaxed)
}

struct DialogState {
    command: u32,
    default_button: u32,
    name_edit: HWND,
    text_edit: HWND,
    name_value: String,
    text_value: String,
    edits: Vec<(HWND, bool)>,
}

impl DialogState {
    unsafe fn capture(&mut self) {
        unsafe {
            if !self.name_edit.is_null() {
                self.name_value = read_window_text(self.name_edit);
            }
            if !self.text_edit.is_null() {
                self.text_value = read_window_text(self.text_edit);
            }
        }
    }
}

unsafe fn read_window_text(hwnd: HWND) -> String {
    unsafe {
        let length = GetWindowTextLengthW(hwnd);
        if length <= 0 {
            return String::new();
        }
        let mut buffer = vec![0u16; length as usize + 1];
        let written = GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32);
        String::from_utf16_lossy(&buffer[..written.max(0) as usize])
    }
}

unsafe extern "system" fn dialog_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match message {
            WM_COMMAND => {
                let mut id = (wparam & 0xFFFF) as u32;
                let notification = ((wparam >> 16) & 0xFFFF) as u32;
                if notification == BN_CLICKED {
                    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DialogState;
                    if !state.is_null() {
                        let state = &mut *state;
                        if id == IDOK as u32 && state.default_button != IDOK as u32 {
                            id = state.default_button;
                        }
                        state.command = id;
                        state.capture();
                        DestroyWindow(hwnd);
                    }
                }
                0
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }
}

/// Subclass for edit controls: Esc cancels, Enter confirms single-line fields
/// and Ctrl+Enter confirms multi-line fields.
unsafe extern "system" fn edit_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if message == WM_KEYDOWN {
            let key = wparam as u32;
            let dialog = GetParent(hwnd);
            let state = GetWindowLongPtrW(dialog, GWLP_USERDATA) as *const DialogState;
            if !state.is_null() {
                let state = &*state;
                if key == VK_ESCAPE as u32 {
                    PostMessageW(dialog, WM_COMMAND, IDCANCEL as usize, 0);
                    return 0;
                }
                if key == VK_RETURN as u32 {
                    let multiline = state
                        .edits
                        .iter()
                        .find(|(handle, _)| *handle == hwnd)
                        .is_some_and(|(_, multiline)| *multiline);
                    let control_down = GetKeyState(VK_CONTROL as i32) < 0;
                    if !multiline || control_down {
                        PostMessageW(dialog, WM_COMMAND, IDOK as usize, 0);
                        return 0;
                    }
                }
            }
        }
        let original: WNDPROC =
            std::mem::transmute(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as usize);
        CallWindowProcW(original, hwnd, message, wparam, lparam)
    }
}

struct DialogSpec<'a> {
    title: &'a str,
    message: Option<&'a str>,
    /// `Some(label)` shows the single-line name field; an empty label hides the caption.
    name_label: Option<&'a str>,
    name_initial: &'a str,
    text: Option<&'a str>,
    warning: Option<&'a str>,
    secure: bool,
    /// Left-to-right: `(command id, label, is default)`.
    buttons: Vec<(u32, &'a str, bool)>,
}

struct DialogResult {
    command: u32,
    name: String,
    text: String,
}

fn run(spec: DialogSpec<'_>) -> Option<DialogResult> {
    if !ensure_class() {
        return None;
    }
    unsafe {
        let instance = GetModuleHandleW(null());
        let dpi = GetDpiForSystem().max(96) as f32 / 96.0;
        let scale = |value: f32| (value * dpi).round() as i32;
        let width = scale(460.);
        let pad = scale(16.);
        let gap = scale(8.);
        let label_height = scale(18.);
        let edit_height = scale(24.);
        let text_height = scale(240.);
        let message_height = scale(76.);
        let warning_height = scale(22.);
        let button_height = scale(30.);
        let button_width = scale(104.);
        let content_width = width - pad * 2;

        let has_message = spec.message.is_some();
        let has_label = spec.name_label.is_some_and(|label| !label.is_empty());
        let has_name = spec.name_label.is_some();
        let has_text = spec.text.is_some();
        let has_warning = spec.warning.is_some();

        let mut cursor_y = pad;
        let message_y = cursor_y;
        if has_message {
            cursor_y += message_height + scale(12.);
        }
        let label_y = cursor_y;
        if has_label {
            cursor_y += label_height + scale(4.);
        }
        let name_y = cursor_y;
        if has_name {
            cursor_y += edit_height + scale(10.);
        }
        let text_y = cursor_y;
        if has_text {
            cursor_y += text_height + scale(10.);
        }
        let warning_y = cursor_y;
        if has_warning {
            cursor_y += warning_height + scale(8.);
        }
        let buttons_y = cursor_y;
        let client_height = buttons_y + button_height + pad;

        let style = WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_VISIBLE;
        let exstyle = WS_EX_DLGMODALFRAME | WS_EX_TOPMOST | WS_EX_CONTROLPARENT;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: client_height,
        };
        AdjustWindowRectEx(&mut rect, style, 0, exstyle);
        let window_width = rect.right - rect.left;
        let window_height = rect.bottom - rect.top;
        let mut x = (GetSystemMetrics(SM_CXSCREEN) - window_width) / 2;
        let mut y = (GetSystemMetrics(SM_CYSCREEN) - window_height) / 2;
        let foreground = GetForegroundWindow();
        if !foreground.is_null() && IsWindowVisible(foreground) != 0 {
            let mut bounds: RECT = zeroed();
            if GetWindowRect(foreground, &mut bounds) != 0 {
                x = bounds.left + ((bounds.right - bounds.left) - window_width) / 2;
                y = bounds.top + ((bounds.bottom - bounds.top) - window_height) / 2;
            }
        }

        let default_button = spec
            .buttons
            .iter()
            .find(|(_, _, default)| *default)
            .map(|(id, _, _)| *id)
            .unwrap_or(IDOK as u32);
        let mut state = DialogState {
            command: 0,
            default_button,
            name_edit: null_mut(),
            text_edit: null_mut(),
            name_value: String::new(),
            text_value: String::new(),
            edits: Vec::new(),
        };
        let state_ptr: *mut DialogState = &mut state;

        let class = wide(CLASS_NAME);
        let title = wide(spec.title);
        let dialog = CreateWindowExW(
            exstyle,
            class.as_ptr(),
            title.as_ptr(),
            style,
            x,
            y,
            window_width,
            window_height,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if dialog.is_null() {
            return None;
        }
        SetWindowLongPtrW(dialog, GWLP_USERDATA, state_ptr as isize);

        let face = wide("Segoe UI");
        let font = CreateFontW(
            -scale(12.),
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            face.as_ptr(),
        );
        let create = |class: &str,
                      text: &str,
                      style: u32,
                      exstyle: u32,
                      x: i32,
                      y: i32,
                      w: i32,
                      h: i32,
                      id: u32|
         -> HWND {
            let class = wide(class);
            let text = wide(text);
            let control = CreateWindowExW(
                exstyle,
                class.as_ptr(),
                text.as_ptr(),
                style,
                x,
                y,
                w,
                h,
                dialog,
                id as usize as HMENU,
                instance,
                null(),
            );
            if !control.is_null() {
                SendMessageW(control, WM_SETFONT, font as usize, 1);
            }
            control
        };
        let static_style = WS_CHILD | WS_VISIBLE | SS_NOPREFIX;
        let edit_style = WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER;

        if let Some(message) = spec.message {
            create(
                "STATIC",
                message,
                static_style,
                0,
                pad,
                message_y,
                content_width,
                message_height,
                0,
            );
        }
        if let Some(label) = spec.name_label.filter(|label| !label.is_empty()) {
            create(
                "STATIC",
                label,
                static_style,
                0,
                pad,
                label_y,
                content_width,
                label_height,
                0,
            );
        }
        if has_name {
            let mut style = edit_style | ES_AUTOHSCROLL as u32;
            if spec.secure {
                style |= ES_PASSWORD as u32;
            }
            let edit = create(
                "EDIT",
                spec.name_initial,
                style,
                0,
                pad,
                name_y,
                content_width,
                edit_height,
                0,
            );
            if !edit.is_null() {
                let original = SetWindowLongPtrW(
                    edit,
                    GWLP_WNDPROC,
                    edit_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT
                        as usize as isize,
                );
                let _ = original;
                state.edits.push((edit, false));
                state.name_edit = edit;
            }
        }
        if let Some(text) = spec.text {
            let edit = create(
                "EDIT",
                text,
                edit_style
                    | WS_VSCROLL
                    | ES_MULTILINE as u32
                    | ES_AUTOVSCROLL as u32
                    | ES_WANTRETURN as u32
                    | ES_NOHIDESEL as u32,
                0,
                pad,
                text_y,
                content_width,
                text_height,
                0,
            );
            if !edit.is_null() {
                SetWindowLongPtrW(
                    edit,
                    GWLP_WNDPROC,
                    edit_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT
                        as usize as isize,
                );
                state.edits.push((edit, true));
                state.text_edit = edit;
            }
        }
        if let Some(warning) = spec.warning {
            create(
                "STATIC",
                warning,
                static_style,
                0,
                pad,
                warning_y,
                content_width,
                warning_height,
                0,
            );
        }
        let count = spec.buttons.len() as i32;
        for (index, (id, label, default)) in spec.buttons.iter().enumerate() {
            let index = index as i32;
            let button_x = width - pad - (count - index) * button_width - (count - index - 1) * gap;
            let button_style = WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | if *default {
                    BS_DEFPUSHBUTTON as u32
                } else {
                    BS_PUSHBUTTON as u32
                };
            create(
                "BUTTON",
                label,
                button_style,
                0,
                button_x,
                buttons_y,
                button_width,
                button_height,
                *id,
            );
        }

        ShowWindow(dialog, SW_SHOW);
        SetForegroundWindow(dialog);
        BringWindowToTop(dialog);
        let focus = if !state.name_edit.is_null() {
            state.name_edit
        } else {
            state.text_edit
        };
        if !focus.is_null() {
            SetFocus(focus);
        }

        let mut message: MSG = zeroed();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(dialog, &message) == 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        DeleteObject(font);

        if state.command == 0 || state.command == IDCANCEL as u32 {
            return None;
        }
        let result = DialogResult {
            command: state.command,
            name: std::mem::take(&mut state.name_value),
            text: std::mem::take(&mut state.text_value),
        };
        Some(result)
    }
}

pub fn confirm_dialog(title: &str, message: &str, confirm: &str, cancel: &str) -> bool {
    run(DialogSpec {
        title,
        message: Some(message),
        name_label: None,
        name_initial: "",
        text: None,
        warning: None,
        secure: false,
        buttons: vec![
            (IDOK as u32, confirm, true),
            (IDCANCEL as u32, cancel, false),
        ],
    })
    .is_some()
}

pub fn confirm_file_copy(
    title: &str,
    message: &str,
    copy: &str,
    keep: &str,
    cancel: &str,
) -> Option<bool> {
    let result = run(DialogSpec {
        title,
        message: Some(message),
        name_label: None,
        name_initial: "",
        text: None,
        warning: None,
        secure: false,
        buttons: vec![
            (BUTTON_CHOICE_COPY, copy, true),
            (BUTTON_CHOICE_KEEP, keep, false),
            (IDCANCEL as u32, cancel, false),
        ],
    })?;
    match result.command {
        BUTTON_CHOICE_COPY => Some(true),
        BUTTON_CHOICE_KEEP => Some(false),
        _ => None,
    }
}

pub fn edit_dialog(
    title: &str,
    confirm: &str,
    cancel: &str,
    placeholder: &str,
    name: &str,
    text: Option<&str>,
    warning: Option<&str>,
) -> Option<(String, Option<String>)> {
    let result = run(DialogSpec {
        title,
        message: None,
        name_label: Some(placeholder),
        name_initial: name,
        text,
        warning,
        secure: false,
        buttons: vec![
            (IDOK as u32, confirm, true),
            (IDCANCEL as u32, cancel, false),
        ],
    })?;
    Some((result.name.trim().to_owned(), text.map(|_| result.text)))
}

pub fn edit_text(title: &str, initial: &str, chinese: bool) -> Option<String> {
    let result = run(DialogSpec {
        title,
        message: None,
        name_label: None,
        name_initial: "",
        text: Some(initial),
        warning: None,
        secure: false,
        buttons: vec![
            (IDOK as u32, if chinese { "保存" } else { "Save" }, true),
            (
                IDCANCEL as u32,
                if chinese { "取消" } else { "Cancel" },
                false,
            ),
        ],
    })?;
    Some(result.text)
}

pub fn prompt_text(title: &str, initial: &str, secure: bool, chinese: bool) -> Option<String> {
    let result = run(DialogSpec {
        title,
        message: None,
        name_label: Some(""),
        name_initial: initial,
        text: None,
        warning: None,
        secure,
        buttons: vec![
            (IDOK as u32, if chinese { "保存" } else { "Save" }, true),
            (
                IDCANCEL as u32,
                if chinese { "取消" } else { "Cancel" },
                false,
            ),
        ],
    })?;
    Some(result.name)
}

pub fn choose_apps(chinese: bool) -> Vec<String> {
    unsafe {
        let mut buffer = vec![0u16; 32_768];
        let filter: Vec<u16> = "Programs (*.exe)\0*.exe\0All files (*.*)\0*.*\0\0"
            .encode_utf16()
            .collect();
        let title: Vec<u16> = (if chinese {
            "选择应用"
        } else {
            "Choose Applications"
        })
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
        let mut dialog: OPENFILENAMEW = zeroed();
        dialog.lStructSize = size_of::<OPENFILENAMEW>() as u32;
        dialog.hwndOwner = GetForegroundWindow();
        dialog.lpstrFilter = filter.as_ptr();
        dialog.lpstrFile = buffer.as_mut_ptr();
        dialog.nMaxFile = buffer.len() as u32;
        dialog.lpstrTitle = title.as_ptr();
        dialog.Flags = OFN_ALLOWMULTISELECT
            | OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_HIDEREADONLY
            | OFN_NOCHANGEDIR;
        if GetOpenFileNameW(&mut dialog) == 0 {
            return Vec::new();
        }
        let mut length = 0;
        while length + 1 < buffer.len() && !(buffer[length] == 0 && buffer[length + 1] == 0) {
            length += 1;
        }
        let segments: Vec<String> = buffer[..length]
            .split(|value| *value == 0)
            .filter(|segment| !segment.is_empty())
            .map(String::from_utf16_lossy)
            .collect();
        let mut names = Vec::new();
        match segments.as_slice() {
            [] => {}
            [single] => {
                if let Some(name) = std::path::Path::new(single).file_name() {
                    names.push(name.to_string_lossy().into_owned());
                }
            }
            [directory, files @ ..] => {
                for file in files {
                    if let Some(name) = std::path::Path::new(file).file_name() {
                        let _ = directory;
                        names.push(name.to_string_lossy().into_owned());
                    }
                }
            }
        }
        names.sort();
        names.dedup();
        names
    }
}
