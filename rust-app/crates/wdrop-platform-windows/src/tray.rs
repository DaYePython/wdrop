use super::instance::TRAY_CLASS_NAME;
use super::{DropEvent, Hover, IncomingDrop, SendToRequest, StatusAction, Zone, icons};
use chrono::{DateTime, Local};
use gpui::Keystroke;
use std::{
    cell::RefCell,
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender, SyncSender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{GetLastError, HWND, LPARAM, POINT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey},
        Shell::{
            NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
            Shell_NotifyIconW,
        },
        WindowsAndMessaging::{
            AppendMenuW, CallNextHookEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
            DestroyMenu, DestroyWindow, DispatchMessageW, GUI_INMENUMODE, GUI_INMOVESIZE,
            GUITHREADINFO, GetCursorPos, GetGUIThreadInfo, GetMessageW, HC_ACTION, MF_GRAYED,
            MF_SEPARATOR, MF_STRING, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, PeekMessageW, PostMessageW,
            PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow,
            SetWindowsHookExW, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage,
            UnhookWindowsHookEx, WH_MOUSE_LL, WM_APP, WM_COPYDATA, WM_DESTROY, WM_HOTKEY,
            WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONUP, WM_USER, WNDCLASSW,
            WS_EX_TOOLWINDOW, WS_POPUP,
        },
    },
};

use super::drop::{DropUpdateSlot, ImportHandlerSlot};
use super::shake::ShakeDetector;

const TRAY_CALLBACK: u32 = WM_USER + 41;
const WAKE_MESSAGE: u32 = WM_APP + 41;
const MENU_OPEN_SHEET: u32 = 100;
const MENU_OPEN_SHELF: u32 = 101;
const MENU_OPEN_LIBRARY: u32 = 102;
const MENU_OPEN_MANAGER: u32 = 103;
const MENU_PAUSE_FIVE: u32 = 110;
const MENU_PAUSE_HOUR: u32 = 111;
const MENU_PAUSE_INDEFINITELY: u32 = 112;
const MENU_RESUME: u32 = 113;
const MENU_RETRY_SAVING: u32 = 114;
const MENU_CANCEL_IMPORT: u32 = 115;
const MENU_UNDO_CUT: u32 = 116;
const MENU_DISABLE_AGENT: u32 = 120;
const MENU_QUIT: u32 = 130;
const MENU_CHECK_UPDATES: u32 = 140;
const MOD_ALT: u32 = 0x0001;
const MOD_CONTROL: u32 = 0x0002;
const MOD_SHIFT: u32 = 0x0004;
const MOD_WIN: u32 = 0x0008;
const MOD_NOREPEAT: u32 = 0x4000;

thread_local! {
    static ACTIVE_STATE: RefCell<Option<Arc<Mutex<TrayState>>>> = const { RefCell::new(None) };
    static ACTIVE_CALLBACK: RefCell<Option<Box<dyn Fn(StatusAction) + Send>>> = const { RefCell::new(None) };
    static TASKBAR_CREATED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static SHAKE_HANDLER_SLOT: RefCell<Option<ShakeHandlerSlot>> = const { RefCell::new(None) };
    static ACTIVE_SEND_TO: RefCell<Option<SendToHandlerSlot>> = const { RefCell::new(None) };
    static LEFT_BUTTON_DOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static DRAG_SCALE: std::cell::Cell<f64> = const { std::cell::Cell::new(1.) };
    static SHAKE_DETECTOR: RefCell<ShakeDetector> = const { RefCell::new(ShakeDetector::new()) };
}

#[derive(Clone)]
struct HotkeySpec {
    modifiers: u32,
    virtual_key: u32,
    label: String,
}

#[derive(Clone)]
struct HotkeyBinding {
    id: i32,
    spec: HotkeySpec,
}

#[derive(Default)]
struct TrayState {
    chinese: bool,
    can_record: bool,
    recording: bool,
    paused: bool,
    save_failed: bool,
    visible: bool,
    classification: Option<String>,
    agent: Option<String>,
    notice: Option<String>,
    undo_cut: Option<Box<dyn FnOnce() + Send>>,
    cancel_import: Option<Arc<AtomicBool>>,
    pause_until: Option<DateTime<Local>>,
    update: Option<(fn() -> bool, fn() -> bool)>,
    bindings: [Option<HotkeyBinding>; 3],
}

enum TrayCommand {
    SetShortcut {
        index: usize,
        spec: Option<HotkeySpec>,
        reply: SyncSender<Result<Option<HotkeyBinding>, String>>,
    },
    SetVisible {
        visible: bool,
        reply: SyncSender<Result<(), String>>,
    },
    Shutdown,
}

pub struct Tray {
    state: Arc<Mutex<TrayState>>,
    commands: Sender<TrayCommand>,
    window: usize,
    worker: Option<JoinHandle<()>>,
    import_handler: ImportHandlerSlot,
    drop_updates: DropUpdateSlot,
    shake_handler: ShakeHandlerSlot,
    send_to_handler: SendToHandlerSlot,
}

type ShakeHandler = Arc<dyn Fn(Option<Hover>) + Send + Sync>;
type ShakeHandlerSlot = Arc<Mutex<Option<ShakeHandler>>>;
type SendToHandler = Arc<dyn Fn(SendToRequest) + Send + Sync>;
type SendToHandlerSlot = Arc<Mutex<Option<SendToHandler>>>;

impl HotkeySpec {
    fn parse(key: &Keystroke) -> Result<Self, String> {
        if key.modifiers.function {
            return Err("The Fn modifier is not supported for global shortcuts".into());
        }
        let mut modifiers = 0;
        if key.modifiers.control {
            modifiers |= MOD_CONTROL;
        }
        if key.modifiers.alt {
            modifiers |= MOD_ALT;
        }
        if key.modifiers.shift {
            modifiers |= MOD_SHIFT;
        }
        if key.modifiers.platform {
            modifiers |= MOD_WIN;
        }
        let (virtual_key, shifted) = virtual_key(&key.key)
            .ok_or_else(|| format!("Unsupported shortcut key: {}", key.key))?;
        if shifted {
            modifiers |= MOD_SHIFT;
        }
        if modifiers == 0 {
            return Err("A global shortcut needs a modifier".into());
        }
        Ok(Self {
            modifiers: modifiers | MOD_NOREPEAT,
            virtual_key,
            label: shortcut_label(key),
        })
    }

    fn matches(&self, other: &Self) -> bool {
        self.modifiers == other.modifiers && self.virtual_key == other.virtual_key
    }
}

impl Tray {
    pub fn install(
        chinese: bool,
        can_record: bool,
        visible: bool,
        shortcuts: [String; 3],
        callback: impl Fn(StatusAction) + Send + 'static,
    ) -> Result<Self, String> {
        let state = Arc::new(Mutex::new(TrayState {
            chinese,
            can_record,
            recording: can_record,
            visible,
            ..TrayState::default()
        }));
        let initial = shortcuts.map(|stored| {
            (!stored.is_empty()).then(|| {
                Keystroke::parse(&stored)
                    .map_err(|error| error.to_string())
                    .and_then(|key| HotkeySpec::parse(&key))
            })
        });
        let (commands, receiver) = mpsc::channel();
        let (ready_sender, ready_receiver) = mpsc::sync_channel(1);
        let import_handler = Arc::new(Mutex::new(None));
        let drop_updates = Arc::new(Mutex::new(None));
        let shake_handler = Arc::new(Mutex::new(None));
        let send_to_handler = Arc::new(Mutex::new(None));
        let thread_state = state.clone();
        let thread_shake_handler = shake_handler.clone();
        let thread_send_to_handler = send_to_handler.clone();
        let worker = thread::Builder::new()
            .name("wdrop-windows-tray".into())
            .spawn(move || {
                run_tray(
                    thread_state,
                    receiver,
                    ready_sender,
                    callback,
                    initial,
                    thread_shake_handler,
                    thread_send_to_handler,
                )
            })
            .map_err(|error| error.to_string())?;
        let window = match ready_receiver.recv().map_err(|error| error.to_string())? {
            Ok(window) => window,
            Err(error) => {
                let _ = worker.join();
                return Err(error);
            }
        };
        Ok(Self {
            state,
            commands,
            window,
            worker: Some(worker),
            import_handler,
            drop_updates,
            shake_handler,
            send_to_handler,
        })
    }

    pub fn set_import_handler<F>(&self, handler: F)
    where
        F: Fn(IncomingDrop) -> bool + Send + Sync + 'static,
    {
        if let Ok(mut slot) = self.import_handler.lock() {
            *slot = Some(Arc::new(handler));
        }
    }

    pub fn import_handler(&self) -> ImportHandlerSlot {
        self.import_handler.clone()
    }

    pub fn drop_updates(&self) -> DropUpdateSlot {
        self.drop_updates.clone()
    }

    pub fn watch_drops<F>(&self, notify: F)
    where
        F: Fn(DropEvent) + Send + Sync + 'static,
    {
        if let Ok(mut slot) = self.drop_updates.lock() {
            *slot = Some(Arc::new(notify));
        }
    }

    pub fn watch_shakes<F>(&self, notify: F)
    where
        F: Fn(Option<Hover>) + Send + Sync + 'static,
    {
        if let Ok(mut slot) = self.shake_handler.lock() {
            *slot = Some(Arc::new(notify));
        }
    }

    pub fn set_send_to_handler<F>(&self, handler: F)
    where
        F: Fn(SendToRequest) + Send + Sync + 'static,
    {
        if let Ok(mut slot) = self.send_to_handler.lock() {
            *slot = Some(Arc::new(handler));
        }
    }

    pub fn set_shortcut(&self, index: usize, key: Option<&Keystroke>) -> Result<(), String> {
        let spec = key.map(HotkeySpec::parse).transpose()?;
        let (reply, response) = mpsc::sync_channel(1);
        self.commands
            .send(TrayCommand::SetShortcut { index, spec, reply })
            .map_err(|error| error.to_string())?;
        wake_thread(self.window)?;
        response.recv().map_err(|error| error.to_string())??;
        Ok(())
    }

    pub fn shortcut_labels(&self) -> [String; 3] {
        self.state
            .lock()
            .map(|state| {
                std::array::from_fn(|index| {
                    state.bindings[index]
                        .as_ref()
                        .map(|binding| binding.spec.label.clone())
                        .unwrap_or_default()
                })
            })
            .unwrap_or_default()
    }

    pub fn set_visible(&self, visible: bool) {
        let (reply, response) = mpsc::sync_channel(1);
        if self
            .commands
            .send(TrayCommand::SetVisible { visible, reply })
            .is_ok()
            && wake_thread(self.window).is_ok()
        {
            let _ = response.recv();
        }
    }

    pub fn is_visible(&self) -> bool {
        self.state.lock().is_ok_and(|state| state.visible)
    }

    pub fn set_recording(&self, recording: bool) {
        if let Ok(mut state) = self.state.lock() {
            state.recording = recording;
        }
    }

    pub fn set_recording_state(&self, paused: bool, save_failed: bool) {
        if let Ok(mut state) = self.state.lock() {
            state.paused = paused;
            state.save_failed = save_failed;
        }
    }

    pub fn set_pause_duration(&self, duration: Option<Duration>) {
        if let Ok(mut state) = self.state.lock() {
            state.pause_until = duration.map(|delay| Local::now() + delay);
        }
    }

    pub fn set_classification(&self, label: Option<String>) {
        if let Ok(mut state) = self.state.lock() {
            state.classification = label;
        }
    }

    pub fn set_agent(&self, label: Option<String>) {
        if let Ok(mut state) = self.state.lock() {
            state.agent = label;
        }
    }

    pub fn set_update_handler(&self, available: fn() -> bool, check: fn() -> bool) {
        if let Ok(mut state) = self.state.lock() {
            state.update = Some((available, check));
        }
    }

    pub fn set_notice(&self, notice: Option<String>) {
        if let Ok(mut state) = self.state.lock() {
            state.notice = notice;
        }
    }

    pub fn offer_cut_undo(&self, undo: impl FnOnce() + Send + 'static) {
        if let Ok(mut state) = self.state.lock() {
            state.undo_cut = Some(Box::new(undo));
        }
    }

    pub fn set_import_cancel(&self, cancel: Option<Arc<AtomicBool>>) {
        if let Ok(mut state) = self.state.lock() {
            state.cancel_import = cancel;
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let _ = self.commands.send(TrayCommand::Shutdown);
        let _ = wake_thread(self.window);
        self.worker.take();
    }
}

struct Registry {
    slots: [Option<HotkeyBinding>; 3],
    next_id: i32,
}

trait HotkeyApi {
    fn register(&mut self, id: i32, spec: &HotkeySpec) -> Result<(), String>;
    fn unregister(&mut self, id: i32) -> Result<(), String>;
}

struct Win32HotkeyApi(HWND);

impl HotkeyApi for Win32HotkeyApi {
    fn register(&mut self, id: i32, spec: &HotkeySpec) -> Result<(), String> {
        if unsafe { RegisterHotKey(self.0, id, spec.modifiers, spec.virtual_key) } == 0 {
            Err("This shortcut is already in use. Choose another.".into())
        } else {
            Ok(())
        }
    }

    fn unregister(&mut self, id: i32) -> Result<(), String> {
        if unsafe { UnregisterHotKey(self.0, id) } == 0 {
            Err(last_error())
        } else {
            Ok(())
        }
    }
}

impl Registry {
    fn new() -> Self {
        Self {
            slots: std::array::from_fn(|_| None),
            next_id: 0x5100,
        }
    }

    fn set(
        &mut self,
        api: &mut impl HotkeyApi,
        index: usize,
        spec: Option<HotkeySpec>,
    ) -> Result<Option<HotkeyBinding>, String> {
        if index >= self.slots.len() {
            return Err("Shortcut index is out of range".into());
        }
        let Some(spec) = spec else {
            if let Some(binding) = &self.slots[index]
                && let Err(error) = api.unregister(binding.id)
            {
                return Err(error);
            }
            self.slots[index] = None;
            return Ok(None);
        };
        if self.slots.iter().enumerate().any(|(slot, binding)| {
            slot != index
                && binding
                    .as_ref()
                    .is_some_and(|binding| binding.spec.matches(&spec))
        }) {
            return Err("This shortcut is already assigned to another action".into());
        }
        if self.slots[index]
            .as_ref()
            .is_some_and(|binding| binding.spec.matches(&spec))
        {
            let binding = self.slots[index].as_mut().unwrap();
            binding.spec = spec;
            return Ok(Some(binding.clone()));
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(0x5100);
        api.register(id, &spec)?;
        if let Some(previous) = &self.slots[index]
            && let Err(error) = api.unregister(previous.id)
        {
            let _ = api.unregister(id);
            return Err(error);
        }
        let binding = HotkeyBinding { id, spec };
        self.slots[index] = Some(binding.clone());
        Ok(Some(binding))
    }
}

fn run_tray(
    state: Arc<Mutex<TrayState>>,
    commands: Receiver<TrayCommand>,
    ready: SyncSender<Result<usize, String>>,
    callback: impl Fn(StatusAction) + Send + 'static,
    initial: [Option<Result<HotkeySpec, String>>; 3],
    shake_handler: ShakeHandlerSlot,
    send_to_handler: SendToHandlerSlot,
) {
    unsafe {
        let mut message: MSG = zeroed();
        PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE);
    }
    ACTIVE_STATE.with(|active| *active.borrow_mut() = Some(state.clone()));
    ACTIVE_CALLBACK.with(|active| *active.borrow_mut() = Some(Box::new(callback)));
    SHAKE_HANDLER_SLOT.with(|active| *active.borrow_mut() = Some(shake_handler));
    ACTIVE_SEND_TO.with(|active| *active.borrow_mut() = Some(send_to_handler));
    let taskbar_created_name: Vec<u16> = "TaskbarCreated"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    TASKBAR_CREATED.with(|message| {
        message.set(unsafe { RegisterWindowMessageW(taskbar_created_name.as_ptr()) })
    });

    let instance = unsafe { GetModuleHandleW(null()) };
    if instance.is_null() {
        let _ = ready.send(Err(last_error()));
        clear_thread_state();
        return;
    }
    super::instance::install_send_to_entries();
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        lpszClassName: TRAY_CLASS_NAME.as_ptr(),
        ..unsafe { zeroed() }
    };
    if unsafe { RegisterClassW(&class) } == 0 && unsafe { GetLastError() } != 1410 {
        let _ = ready.send(Err(last_error()));
        clear_thread_state();
        return;
    }
    let window = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            TRAY_CLASS_NAME.as_ptr(),
            null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        )
    };
    if window.is_null() {
        let _ = ready.send(Err(last_error()));
        clear_thread_state();
        return;
    }
    let mouse_hook =
        unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(low_level_mouse_proc), instance, 0) };

    let mut registry = Registry::new();
    let mut hotkey_api = Win32HotkeyApi(window);
    for (index, parsed) in initial.into_iter().enumerate() {
        if let Some(parsed) = parsed {
            match parsed.and_then(|spec| registry.set(&mut hotkey_api, index, Some(spec))) {
                Ok(binding) => update_binding(&state, index, binding),
                Err(error) => eprintln!("Could not restore Windows shortcut {index}: {error}"),
            }
        }
    }

    let initially_visible = state.lock().is_ok_and(|state| state.visible);
    if initially_visible && !ensure_tray_icon(window) {
        eprintln!("无法创建托盘图标，保留已注册的快捷键。{}", last_error());
        if let Ok(mut state) = state.lock() {
            state.visible = false;
        }
    }
    let _ = ready.send(Ok(window as usize));

    loop {
        let mut message: MSG = unsafe { zeroed() };
        let result = unsafe { GetMessageW(&mut message, null_mut(), 0, 0) };
        if result <= 0 {
            break;
        }
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        if process_commands(&commands, &mut registry, &mut hotkey_api, window, &state) {
            break;
        }
    }

    tray_icon(window, NIM_DELETE);
    if !mouse_hook.is_null() {
        unsafe { UnhookWindowsHookEx(mouse_hook) };
    }
    for binding in registry.slots.iter().flatten() {
        let _ = hotkey_api.unregister(binding.id);
    }
    unsafe {
        DestroyWindow(window);
    }
    clear_thread_state();
    SHAKE_HANDLER_SLOT.with(|active| *active.borrow_mut() = None);
    ACTIVE_SEND_TO.with(|active| *active.borrow_mut() = None);
}

unsafe extern "system" fn low_level_mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> isize {
    if code == HC_ACTION as i32 {
        let event = unsafe { (lparam as *const MSLLHOOKSTRUCT).as_ref() };
        if let Some(event) = event {
            let time = event.time as f64 / 1_000.;
            match wparam as u32 {
                WM_LBUTTONDOWN => {
                    LEFT_BUTTON_DOWN.with(|down| down.set(true));
                    let dpi = unsafe {
                        windows_sys::Win32::UI::HiDpi::GetDpiForWindow(
                            windows_sys::Win32::UI::WindowsAndMessaging::WindowFromPoint(event.pt),
                        )
                    };
                    DRAG_SCALE.set(dpi.max(96) as f64 / 96.);
                    SHAKE_DETECTOR.with(|detector| detector.borrow_mut().down());
                }
                WM_MOUSEMOVE if LEFT_BUTTON_DOWN.with(std::cell::Cell::get) => {
                    let shaken = SHAKE_DETECTOR.with(|detector| {
                        detector
                            .borrow_mut()
                            .drag(event.pt.x as f64 / DRAG_SCALE.get(), time)
                    });
                    if shaken && drag_can_open_sheet() {
                        SHAKE_HANDLER_SLOT.with(|slot| {
                            let handler = slot.borrow().as_ref().and_then(|slot| {
                                slot.lock().ok().and_then(|handler| handler.clone())
                            });
                            if let Some(handler) = handler {
                                handler(Some(Hover::default()));
                            }
                        });
                    }
                }
                WM_LBUTTONUP => {
                    LEFT_BUTTON_DOWN.with(|down| down.set(false));
                    let shaken = SHAKE_DETECTOR.with(|detector| detector.borrow_mut().up());
                    if shaken {
                        SHAKE_HANDLER_SLOT.with(|slot| {
                            let handler = slot.borrow().as_ref().and_then(|slot| {
                                slot.lock().ok().and_then(|handler| handler.clone())
                            });
                            if let Some(handler) = handler {
                                handler(None);
                            }
                        });
                    }
                }
                _ => {}
            }
        }
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

fn drag_can_open_sheet() -> bool {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetGUIThreadInfo(0, &mut info) } == 0 {
        return true;
    }
    info.flags & (GUI_INMOVESIZE | GUI_INMENUMODE) == 0
}

fn process_commands(
    commands: &Receiver<TrayCommand>,
    registry: &mut Registry,
    hotkey_api: &mut Win32HotkeyApi,
    window: HWND,
    state: &Arc<Mutex<TrayState>>,
) -> bool {
    let mut shutdown = false;
    while let Ok(command) = commands.try_recv() {
        match command {
            TrayCommand::SetShortcut { index, spec, reply } => {
                let result = registry.set(hotkey_api, index, spec);
                if let Ok(binding) = &result {
                    update_binding(state, index, binding.clone());
                }
                let _ = reply.send(result);
            }
            TrayCommand::SetVisible { visible, reply } => {
                let result = if visible {
                    ensure_tray_icon(window)
                        .then_some(())
                        .ok_or_else(last_error)
                } else {
                    tray_icon(window, NIM_DELETE);
                    Ok(())
                };
                if result.is_ok() {
                    if let Ok(mut state) = state.lock() {
                        state.visible = visible;
                    }
                }
                let _ = reply.send(result);
            }
            TrayCommand::Shutdown => shutdown = true,
        }
    }
    shutdown
}

fn update_binding(state: &Arc<Mutex<TrayState>>, index: usize, binding: Option<HotkeyBinding>) {
    if let Ok(mut state) = state.lock()
        && let Some(slot) = state.bindings.get_mut(index)
    {
        *slot = binding;
    }
}

fn clear_thread_state() {
    ACTIVE_CALLBACK.with(|active| *active.borrow_mut() = None);
    ACTIVE_STATE.with(|active| *active.borrow_mut() = None);
}

fn wake_thread(window: usize) -> Result<(), String> {
    if unsafe { PostMessageW(window as HWND, WAKE_MESSAGE, 0, 0) } == 0 {
        Err(last_error())
    } else {
        Ok(())
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    if message == WM_HOTKEY {
        let index = ACTIVE_STATE.with(|active| {
            active
                .borrow()
                .as_ref()
                .and_then(|state| state.lock().ok())
                .and_then(|state| {
                    state.bindings.iter().position(|binding| {
                        binding
                            .as_ref()
                            .is_some_and(|binding| binding.id == wparam as i32)
                    })
                })
        });
        if let Some(index) = index {
            dispatch_action(action_for_index(index));
        }
        return 0;
    }
    if message == TRAY_CALLBACK {
        match lparam as u32 {
            WM_LBUTTONUP => dispatch_action(StatusAction::ToggleSheet),
            WM_RBUTTONUP => show_context_menu(window),
            _ => {}
        }
        return 0;
    }
    if message == WM_COPYDATA {
        let accepted = unsafe { receive_send_to(lparam) };
        return accepted as isize;
    }
    let taskbar_created = TASKBAR_CREATED.with(std::cell::Cell::get);
    if taskbar_created != 0 && message == taskbar_created {
        let visible = ACTIVE_STATE.with(|active| {
            active
                .borrow()
                .as_ref()
                .is_some_and(|state| state.lock().is_ok_and(|state| state.visible))
        });
        if visible {
            ensure_tray_icon(window);
        }
        return 0;
    }
    if message == WAKE_MESSAGE {
        return 0;
    }
    if message == WM_DESTROY {
        unsafe {
            PostQuitMessage(0);
        }
        return 0;
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

unsafe fn receive_send_to(lparam: LPARAM) -> bool {
    let Some(data) = (unsafe {
        (lparam as *const windows_sys::Win32::System::DataExchange::COPYDATASTRUCT).as_ref()
    }) else {
        return false;
    };
    if data.dwData != 0x5744_524f || data.lpData.is_null() || data.cbData < 4 {
        return false;
    }
    let units =
        unsafe { std::slice::from_raw_parts(data.lpData.cast::<u16>(), data.cbData as usize / 2) };
    let mut parts = units.split(|unit| *unit == 0);
    let Some(zone) = parts.next().map(String::from_utf16_lossy) else {
        return false;
    };
    let paths = parts
        .filter(|part| !part.is_empty())
        .map(|part| std::path::PathBuf::from(String::from_utf16_lossy(part)))
        .collect::<Vec<_>>();
    if paths.is_empty() {
        return false;
    }
    let request = SendToRequest {
        zone: if zone == "library" {
            Zone::Library
        } else {
            Zone::Shelf
        },
        paths,
    };
    let handler = ACTIVE_SEND_TO.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|slot| slot.lock().ok().and_then(|handler| handler.clone()))
    });
    if let Some(handler) = handler {
        handler(request);
        true
    } else {
        false
    }
}

fn dispatch_action(action: StatusAction) {
    ACTIVE_CALLBACK.with(|callback| {
        if let Some(callback) = callback.borrow().as_ref() {
            callback(action);
        }
    });
}

fn show_context_menu(window: HWND) {
    let Some(state_arc) = ACTIVE_STATE.with(|active| active.borrow().clone()) else {
        return;
    };
    let Ok(state) = state_arc.lock() else {
        return;
    };
    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return;
    }

    let mut open_sheet = menu_label("Open Sheet", "打开底部栏", state.chinese);
    if let Some(binding) = &state.bindings[0] {
        open_sheet.push('\t');
        open_sheet.push_str(&binding.spec.label);
    }
    append(menu, MENU_OPEN_SHEET, &open_sheet, false);
    if state.cancel_import.is_some() {
        append(
            menu,
            MENU_CANCEL_IMPORT,
            &menu_label("Cancel Import", "取消导入", state.chinese),
            false,
        );
    }
    if state.undo_cut.is_some() {
        append(
            menu,
            MENU_UNDO_CUT,
            &menu_label("Undo Move", "撤销剪切", state.chinese),
            false,
        );
    }
    if let Some(binding) = &state.bindings[1] {
        let mut label = menu_label("Open Shelf", "打开暂存区", state.chinese);
        label.push('\t');
        label.push_str(&binding.spec.label);
        append(menu, MENU_OPEN_SHELF, &label, false);
    }
    if let Some(binding) = &state.bindings[2] {
        let mut label = menu_label("Open Library", "打开资料库", state.chinese);
        label.push('\t');
        label.push_str(&binding.spec.label);
        append(menu, MENU_OPEN_LIBRARY, &label, false);
    }
    append(
        menu,
        MENU_OPEN_MANAGER,
        &menu_label("Manager & Settings", "管理与设置", state.chinese),
        false,
    );
    unsafe {
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
    }

    if let Some(label) = &state.notice {
        append(menu, 0, label, true);
    }
    if let Some(label) = &state.classification {
        append(menu, 0, label, true);
    }
    if let Some(label) = &state.agent {
        append(menu, 0, label, true);
        append(
            menu,
            MENU_DISABLE_AGENT,
            &menu_label("Turn Off Agent Access", "关闭 Agent 接入", state.chinese),
            false,
        );
    }
    if !state.can_record {
        unsafe {
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
        }
        append(
            menu,
            0,
            &menu_label("Read Only", "只读", state.chinese),
            true,
        );
    } else if state.save_failed {
        unsafe {
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
        }
        append(
            menu,
            MENU_RETRY_SAVING,
            &menu_label("Retry Saving", "重试保存", state.chinese),
            false,
        );
    } else if !state.recording {
        unsafe {
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
        }
        append(
            menu,
            0,
            &menu_label("Recording Off", "记录已关闭", state.chinese),
            true,
        );
    } else if state.paused {
        unsafe {
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
        }
        if let Some(pause_until) = state.pause_until.as_ref() {
            let message = if state.chinese {
                format!("已暂停，{} 恢复", pause_until.format("%H:%M"))
            } else {
                format!("Paused until {}", pause_until.format("%H:%M"))
            };
            append(menu, 0, &message, true);
        }
        append(
            menu,
            MENU_RESUME,
            &menu_label("Resume Recording", "恢复记录", state.chinese),
            false,
        );
    } else {
        unsafe {
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
        }
        append(
            menu,
            MENU_PAUSE_FIVE,
            &menu_label("Pause for 5 Minutes", "暂停 5 分钟", state.chinese),
            false,
        );
        append(
            menu,
            MENU_PAUSE_HOUR,
            &menu_label("Pause for 1 Hour", "暂停 1 小时", state.chinese),
            false,
        );
        append(
            menu,
            MENU_PAUSE_INDEFINITELY,
            &menu_label("Pause Until Resumed", "暂停，直到手动恢复", state.chinese),
            false,
        );
    }
    let update_check = state.update.filter(|(available, _)| available());
    if update_check.is_some() {
        unsafe {
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
        }
        append(
            menu,
            MENU_CHECK_UPDATES,
            &menu_label("Install Update  🔴", "更新版本  🔴", state.chinese),
            false,
        );
    }
    unsafe {
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
    }
    append(
        menu,
        MENU_QUIT,
        &menu_label("Quit wdrop", "退出 wdrop", state.chinese),
        false,
    );
    drop(state);

    let mut point: POINT = unsafe { zeroed() };
    unsafe {
        GetCursorPos(&mut point);
        SetForegroundWindow(window);
    }
    let selected = unsafe {
        TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD,
            point.x,
            point.y,
            0,
            window,
            null(),
        )
    };
    unsafe {
        DestroyMenu(menu);
        PostMessageW(window, 0, 0, 0);
    }
    if selected as u32 == MENU_CANCEL_IMPORT {
        if let Ok(state) = state_arc.lock()
            && let Some(cancel) = state.cancel_import.as_ref()
        {
            cancel.store(true, Ordering::Relaxed);
        }
    } else if selected as u32 == MENU_UNDO_CUT {
        let undo = state_arc
            .lock()
            .ok()
            .and_then(|mut state| state.undo_cut.take());
        if let Some(undo) = undo {
            undo();
        }
    } else if let Some(action) = menu_action(selected as u32) {
        dispatch_action(action);
    } else if selected as u32 == MENU_CHECK_UPDATES
        && let Some((_, check)) = update_check
    {
        check();
    }
}

fn append(
    menu: windows_sys::Win32::UI::WindowsAndMessaging::HMENU,
    id: u32,
    label: &str,
    disabled: bool,
) {
    let label: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
    let flags = MF_STRING | if disabled { MF_GRAYED } else { 0 };
    unsafe {
        AppendMenuW(menu, flags, id as usize, label.as_ptr());
    }
}

fn menu_label(english: &str, chinese: &str, use_chinese: bool) -> String {
    if use_chinese { chinese } else { english }.to_owned()
}

fn menu_action(id: u32) -> Option<StatusAction> {
    Some(match id {
        MENU_OPEN_SHEET => StatusAction::OpenSheet,
        MENU_OPEN_SHELF => StatusAction::OpenShelf,
        MENU_OPEN_LIBRARY => StatusAction::OpenLibrary,
        MENU_OPEN_MANAGER => StatusAction::OpenManagement,
        MENU_PAUSE_FIVE => StatusAction::Pause(Some(Duration::from_secs(5 * 60))),
        MENU_PAUSE_HOUR => StatusAction::Pause(Some(Duration::from_secs(60 * 60))),
        MENU_PAUSE_INDEFINITELY => StatusAction::Pause(None),
        MENU_RESUME => StatusAction::Resume,
        MENU_RETRY_SAVING => StatusAction::RetrySaving,
        MENU_DISABLE_AGENT => StatusAction::DisableAgentAccess,
        MENU_QUIT => StatusAction::Quit,
        _ => return None,
    })
}

fn action_for_index(index: usize) -> StatusAction {
    match index {
        0 => StatusAction::ToggleSheet,
        1 => StatusAction::OpenShelf,
        _ => StatusAction::OpenLibrary,
    }
}

fn tray_icon(window: HWND, action: u32) -> bool {
    let mut data: NOTIFYICONDATAW = unsafe { zeroed() };
    data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = window;
    data.uID = 1;
    if action == NIM_ADD || action == NIM_MODIFY {
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        data.uCallbackMessage = TRAY_CALLBACK;
        data.hIcon = icons::application_icon();
        let tip: Vec<u16> = "wdrop".encode_utf16().chain(std::iter::once(0)).collect();
        data.szTip[..tip.len()].copy_from_slice(&tip);
    }
    unsafe { Shell_NotifyIconW(action, &data) != 0 }
}

fn ensure_tray_icon(window: HWND) -> bool {
    tray_icon(window, NIM_ADD) || tray_icon(window, NIM_MODIFY)
}

fn virtual_key(key: &str) -> Option<(u32, bool)> {
    let (key, shifted) = shifted_key(key);
    let lower = key.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let code = match bytes {
        [letter @ b'a'..=b'z'] => u32::from(letter.to_ascii_uppercase()),
        [digit @ b'0'..=b'9'] => u32::from(*digit),
        [0x3b] => 0xba,
        [0x3d] => 0xbb,
        [0x2c] => 0xbc,
        [0x2d] => 0xbd,
        [0x2e] => 0xbe,
        [0x2f] => 0xbf,
        [0x60] => 0xc0,
        [0x5b] => 0xdb,
        [0x5c] => 0xdc,
        [0x5d] => 0xdd,
        [0x27] => 0xde,
        _ => match lower.as_str() {
            "backspace" => 0x08,
            "tab" => 0x09,
            "enter" | "return" => 0x0d,
            "escape" => 0x1b,
            "space" => 0x20,
            "pageup" => 0x21,
            "pagedown" => 0x22,
            "end" => 0x23,
            "home" => 0x24,
            "left" => 0x25,
            "up" => 0x26,
            "right" => 0x27,
            "down" => 0x28,
            "insert" => 0x2d,
            "delete" => 0x2e,
            _ if lower.starts_with('f') => {
                let number = lower.get(1..)?.parse::<u32>().ok()?;
                if !(1..=24).contains(&number) {
                    return None;
                }
                0x6f + number
            }
            _ => return None,
        },
    };
    Some((code, shifted))
}

fn shifted_key(key: &str) -> (&str, bool) {
    match key {
        "!" => ("1", true),
        "@" => ("2", true),
        "#" => ("3", true),
        "$" => ("4", true),
        "%" => ("5", true),
        "^" => ("6", true),
        "&" => ("7", true),
        "*" => ("8", true),
        "(" => ("9", true),
        ")" => ("0", true),
        "_" => ("-", true),
        "+" => ("=", true),
        "{" => ("[", true),
        "}" => ("]", true),
        "|" => ("\\", true),
        ":" => (";", true),
        "\"" => ("'", true),
        "<" => (",", true),
        ">" => (".", true),
        "?" => ("/", true),
        "~" => ("\x60", true),
        _ => (key, false),
    }
}

fn shortcut_label(key: &Keystroke) -> String {
    let mut labels = Vec::with_capacity(5);
    if key.modifiers.control {
        labels.push("Ctrl".to_owned());
    }
    if key.modifiers.alt {
        labels.push("Alt".to_owned());
    }
    let (key_name, implicitly_shifted) = shifted_key(&key.key);
    if key.modifiers.shift || implicitly_shifted {
        labels.push("Shift".to_owned());
    }
    if key.modifiers.platform {
        labels.push("Win".to_owned());
    }
    labels.push(match key_name {
        "backspace" => "Backspace".to_owned(),
        "delete" => "Delete".to_owned(),
        "escape" => "Esc".to_owned(),
        "enter" | "return" => "Enter".to_owned(),
        "tab" => "Tab".to_owned(),
        "space" => "Space".to_owned(),
        "up" => "Up".to_owned(),
        "down" => "Down".to_owned(),
        "left" => "Left".to_owned(),
        "right" => "Right".to_owned(),
        "home" => "Home".to_owned(),
        "end" => "End".to_owned(),
        "pageup" => "PageUp".to_owned(),
        "pagedown" => "PageDown".to_owned(),
        other => other.to_ascii_uppercase(),
    });
    labels.join("+")
}

fn last_error() -> String {
    std::io::Error::last_os_error().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeHotkeyApi {
        fail_next_register: bool,
        registered: Vec<i32>,
    }

    impl HotkeyApi for FakeHotkeyApi {
        fn register(&mut self, id: i32, _spec: &HotkeySpec) -> Result<(), String> {
            if self.fail_next_register {
                self.fail_next_register = false;
                return Err("shortcut is already registered by another app".into());
            }
            self.registered.push(id);
            Ok(())
        }

        fn unregister(&mut self, id: i32) -> Result<(), String> {
            self.registered.retain(|registered| *registered != id);
            Ok(())
        }
    }

    #[test]
    fn shortcut_labels_and_codes_follow_windows_key_conventions() {
        let shortcut = Keystroke::parse("ctrl-shift-v").unwrap();
        let spec = HotkeySpec::parse(&shortcut).unwrap();
        assert_eq!(spec.modifiers, MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT);
        assert_eq!(spec.virtual_key, u32::from(b'V'));
        assert_eq!(spec.label, "Ctrl+Shift+V");
        let punctuation = Keystroke::parse("cmd-alt-?").unwrap();
        let punctuation = HotkeySpec::parse(&punctuation).unwrap();
        assert_eq!(punctuation.virtual_key, 0xbf);
        assert_eq!(punctuation.label, "Alt+Shift+Win+/");
        assert_eq!(virtual_key("f12").unwrap(), (0x7b, false));
        assert!(virtual_key("f25").is_none());
        assert!(HotkeySpec::parse(&Keystroke::parse("v").unwrap()).is_err());
    }

    #[test]
    fn failed_registration_preserves_the_previous_visible_binding() {
        let mut registry = Registry::new();
        let mut api = FakeHotkeyApi::default();
        let current = HotkeySpec::parse(&Keystroke::parse("ctrl-shift-v").unwrap()).unwrap();
        let replacement = HotkeySpec::parse(&Keystroke::parse("ctrl-alt-v").unwrap()).unwrap();
        registry.set(&mut api, 0, Some(current)).unwrap();
        api.fail_next_register = true;
        assert!(registry.set(&mut api, 0, Some(replacement)).is_err());
        assert_eq!(
            registry.slots[0].as_ref().unwrap().spec.label,
            "Ctrl+Shift+V"
        );
        assert_eq!(api.registered.len(), 1);
    }

    #[test]
    fn duplicate_bindings_are_rejected_and_clear_removes_the_registered_slot() {
        let mut registry = Registry::new();
        let mut api = FakeHotkeyApi::default();
        let key = HotkeySpec::parse(&Keystroke::parse("ctrl-shift-v").unwrap()).unwrap();
        registry.set(&mut api, 0, Some(key.clone())).unwrap();
        assert!(registry.set(&mut api, 1, Some(key)).is_err());
        registry.set(&mut api, 0, None).unwrap();
        assert!(registry.slots[0].is_none());
        assert!(api.registered.is_empty());
    }

    #[test]
    fn menu_actions_match_the_native_tray_commands() {
        assert_eq!(menu_action(MENU_OPEN_SHEET), Some(StatusAction::OpenSheet));
        assert_eq!(
            menu_action(MENU_PAUSE_HOUR),
            Some(StatusAction::Pause(Some(Duration::from_secs(3600))))
        );
        assert_eq!(menu_action(MENU_QUIT), Some(StatusAction::Quit));
        assert_eq!(menu_action(0), None);
    }
}
