//! Cross-platform fallback for Windows and Linux.
//!
//! The production backend is still the macOS implementation.  This module keeps the
//! GPUI UI compiling on the other desktop platforms while the native integrations
//! (tray, drag/drop, Quick Look, login item, updates) are ported one at a time.

use arboard::Clipboard;
use gpui::{BackgroundExecutor, Keystroke, Window};
use serde_json::{Map, Value};
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use wdrop_domain::{PreferenceKey, RegisteredPreferenceDefaults, SheetCardSize, Zone};
use wdrop_persistence::{DragExport, Representation};

pub type Pasteboard = ();

#[derive(Clone, Copy, Debug, Default)]
pub struct PlatformCapabilities;

#[derive(Clone, Copy, Debug, Default)]
pub struct WindowPlacement;

#[derive(Clone, Copy, Debug, Default)]
pub struct MenuAnchor;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlatformWindow;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum SymbolWeight {
    Regular,
    Medium,
    Semibold,
    Bold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginItemStatus {
    Enabled,
    RequiresApproval,
    Disabled,
}

impl LoginItemStatus {
    pub fn is_registered(self) -> bool {
        matches!(self, Self::Enabled | Self::RequiresApproval)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuidedPermission {
    Accessibility,
    FullDiskAccess,
}

impl GuidedPermission {
    pub const DISK_DESCRIPTION: &'static str =
        "Optional. Preview and manage protected files from other apps.";

    pub fn uses_app_picker() -> bool {
        true
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Accessibility => "Automatic Paste",
            Self::FullDiskAccess => "Full Disk Access",
        }
    }

    pub fn open_settings(self) -> bool {
        false
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuideOutcome {
    Granted,
    Finished,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromiseDelivery {
    pub paths: Vec<PathBuf>,
    pub incomplete: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hover {
    pub files: usize,
    pub promised: usize,
    pub image: bool,
    pub supported: bool,
    pub app: Option<String>,
    pub name: Option<String>,
}

pub struct IncomingDrop {
    pub copy: ClipboardSnapshot,
    pub zone: Zone,
    pub mode: wdrop_domain::StorageMode,
    pub collection: Option<[u8; 16]>,
    pub pending: Option<(
        async_channel::Receiver<PromiseDelivery>,
        std::sync::Arc<tempfile::TempDir>,
    )>,
    pub from_sheet: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusAction {
    ToggleSheet,
    OpenSheet,
    OpenShelf,
    OpenLibrary,
    OpenManagement,
    OpenSettings,
    Pause(Option<Duration>),
    Resume,
    RetrySaving,
    DisableAgentAccess,
    Quit,
}

pub struct StatusItem {
    callback: Option<Box<dyn Fn(StatusAction)>>,
    recording: Cell<bool>,
    paused: Cell<bool>,
    save_failed: Cell<bool>,
    visible: Cell<bool>,
    classification: RefCell<Option<Box<dyn Fn() -> Option<&'static str>>>>,
    agent: RefCell<Option<String>>,
    update: Cell<Option<(fn() -> bool, fn() -> bool)>>,
    notice: RefCell<Option<String>>,
    pause_until: Cell<Option<Duration>>,
    import_cancel: RefCell<Option<std::sync::Arc<AtomicBool>>>,
    undo_cut: RefCell<Option<Box<dyn FnOnce()>>>,
    shortcuts: RefCell<[String; 3]>,
}

pub trait StatusItemDropHost {
    fn receive_status_item_drop(&self, path: &Path) -> bool {
        let _ = path;
        false
    }
}

impl StatusItem {
    pub fn install(
        _chinese: bool,
        can_record: bool,
        callback: impl Fn(StatusAction) + 'static,
    ) -> Result<Self, String> {
        Ok(Self {
            callback: Some(Box::new(callback)),
            recording: Cell::new(can_record),
            paused: Cell::new(false),
            save_failed: Cell::new(false),
            visible: Cell::new(true),
            classification: RefCell::new(None),
            agent: RefCell::new(None),
            update: Cell::new(None),
            notice: RefCell::new(None),
            pause_until: Cell::new(None),
            import_cancel: RefCell::new(None),
            undo_cut: RefCell::new(None),
            shortcuts: RefCell::new(["Ctrl+Shift+V".into(), String::new(), String::new()]),
        })
    }

    pub fn set_classification_handler(&self, status: impl Fn() -> Option<&'static str> + 'static) {
        *self.classification.borrow_mut() = Some(Box::new(status));
    }
    pub fn set_agent_status(&self, label: Option<&str>) {
        *self.agent.borrow_mut() = label.map(str::to_owned);
    }
    pub fn set_update_handler(&self, available: fn() -> bool, check: fn() -> bool) {
        self.update.set(Some((available, check)));
    }
    pub fn set_visible(&self, visible: bool) {
        self.visible.set(visible);
    }
    pub fn is_visible(&self) -> bool {
        self.visible.get()
    }
    pub fn set_shortcut(&self, index: usize, key: Option<&Keystroke>) -> Result<(), String> {
        if let Some(slot) = self.shortcuts.borrow_mut().get_mut(index) {
            *slot = key.map_or_else(String::new, shortcut_label);
        }
        Ok(())
    }
    pub fn shortcut_labels(&self) -> [String; 3] {
        self.shortcuts.borrow().clone()
    }
    pub fn offer_cut_undo(&self, undo: impl FnOnce() + 'static) {
        *self.undo_cut.borrow_mut() = Some(Box::new(undo));
    }
    pub fn set_import_cancel(&self, cancel: Option<std::sync::Arc<AtomicBool>>) {
        *self.import_cancel.borrow_mut() = cancel;
    }
    pub fn set_notice(&self, notice: Option<&str>) {
        *self.notice.borrow_mut() = notice.map(str::to_owned);
    }
    pub fn displayed_notice(&self) -> Option<String> {
        self.notice.borrow().clone()
    }
    pub fn set_pause_duration(&self, duration: Option<Duration>) {
        self.pause_until.set(duration);
    }
    pub fn set_recording_state(&self, paused: bool, save_failed: bool) {
        self.paused.set(paused);
        self.save_failed.set(save_failed);
    }
    pub fn set_recording(&self, enabled: bool) {
        self.recording.set(enabled);
    }

    pub fn install_imports(&mut self, _import: impl Fn(IncomingDrop) -> bool + 'static) {}
    pub fn attach_drop_receiver(
        &mut self,
        _window: &Window,
        _database: PathBuf,
    ) -> Result<(), String> {
        Ok(())
    }
    pub fn watch_shakes(&self, _notify: impl Fn(Option<Hover>) + 'static) {}

    pub fn recording(&self) -> bool {
        self.recording.get()
    }
    pub fn paused(&self) -> bool {
        self.paused.get()
    }
    pub fn save_failed(&self) -> bool {
        self.save_failed.get()
    }
    pub fn pause_until(&self) -> Option<Duration> {
        self.pause_until.get()
    }
    pub fn callback(&self) -> Option<&(dyn Fn(StatusAction) + '_)> {
        self.callback.as_deref()
    }
    pub fn classification(&self) -> Option<String> {
        self.classification
            .borrow()
            .as_ref()
            .and_then(|handler| handler().map(str::to_owned))
    }
    pub fn agent(&self) -> Option<String> {
        self.agent.borrow().clone()
    }
    pub fn update(&self) -> Option<(fn() -> bool, fn() -> bool)> {
        self.update.get()
    }
    pub fn import_cancel(&self) -> Option<std::sync::Arc<AtomicBool>> {
        self.import_cancel.borrow().clone()
    }
    pub fn take_undo_cut(&mut self) -> Option<Box<dyn FnOnce()>> {
        self.undo_cut.borrow_mut().take()
    }
}

fn shortcut_label(key: &gpui::Keystroke) -> String {
    let mut labels = Vec::with_capacity(5);
    if key.modifiers.control {
        labels.push("Ctrl".to_owned());
    }
    if key.modifiers.alt {
        labels.push("Alt".to_owned());
    }
    if key.modifiers.shift {
        labels.push("Shift".to_owned());
    }
    if key.modifiers.platform {
        #[cfg(windows)]
        labels.push("Win".to_owned());
        #[cfg(not(windows))]
        labels.push("Super".to_owned());
    }
    let key_label = match key.key.as_str() {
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
    };
    labels.push(key_label);
    labels.join("+")
}

pub enum MenuEntry<T> {
    Item(String, T, bool),
    Section(String),
    Submenu(String, Vec<Self>),
    Separator,
}

#[derive(Clone, Debug)]
pub struct ClipboardSnapshot {
    pub formats: Vec<Representation>,
    pub file_paths: Vec<PathBuf>,
    pub source_app: Option<String>,
    pub source_app_name: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ClipboardError {
    #[error("clipboard unavailable: {0}")]
    Unavailable(String),
    #[error("could not create a clipboard item")]
    ItemCreation,
}

pub struct ClipboardMonitor {
    clipboard: Clipboard,
    last_text: Option<String>,
    policy: RegisteredPreferenceDefaults,
    last_read: std::time::Instant,
}

impl ClipboardMonitor {
    pub fn new() -> Result<Self, ClipboardError> {
        Ok(Self {
            clipboard: Clipboard::new()
                .map_err(|error| ClipboardError::Unavailable(error.to_string()))?,
            last_text: None,
            policy: RegisteredPreferenceDefaults::default(),
            last_read: std::time::Instant::now(),
        })
    }

    pub fn on_pasteboard(_pasteboard: Pasteboard) -> Result<Self, ClipboardError> {
        Self::new()
    }

    pub fn with_preferences(mut self, prefs: &RegisteredPreferenceDefaults) -> Self {
        self.apply_preferences(prefs);
        self
    }

    pub fn apply_preferences(&mut self, prefs: &RegisteredPreferenceDefaults) {
        self.policy = prefs.clone();
    }

    pub fn interval(&self) -> Duration {
        Duration::from_millis(500)
    }

    pub fn reset(&mut self) {
        self.last_text = self.clipboard.get_text().ok();
        self.last_read = std::time::Instant::now();
    }

    pub fn poll(&mut self) -> Option<ClipboardSnapshot> {
        if !self.policy.records_clipboard {
            return None;
        }
        let text = self.clipboard.get_text().ok()?;
        if text.is_empty() || self.last_text.as_deref() == Some(&text) {
            return None;
        }
        self.last_text = Some(text.clone());
        self.last_read = std::time::Instant::now();
        Some(ClipboardSnapshot {
            formats: vec![Representation::plain_text(&text)],
            file_paths: Vec::new(),
            source_app: None,
            source_app_name: None,
        })
    }
}

pub fn write_clipboard(formats: &[Representation]) -> Result<(), ClipboardError> {
    let text = formats
        .iter()
        .find(|format| {
            format.type_id.contains("plain-text") || format.type_id == "public.utf8-plain-text"
        })
        .and_then(|format| String::from_utf8(format.data.clone()).ok());
    let Some(text) = text else {
        return Err(ClipboardError::ItemCreation);
    };
    let mut clipboard =
        Clipboard::new().map_err(|error| ClipboardError::Unavailable(error.to_string()))?;
    clipboard
        .set_text(text)
        .map_err(|error| ClipboardError::Unavailable(error.to_string()))
}

pub fn write_to_pasteboard(
    _board: &Pasteboard,
    formats: &[Representation],
) -> Result<(), ClipboardError> {
    write_clipboard(formats)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteOutcome {
    Pasted,
    CopyOnly,
    Cancelled,
}

pub struct PasteRequest {
    formats: Vec<Representation>,
}

impl PasteRequest {
    pub fn prepare(_private_board: Option<Pasteboard>) -> Self {
        Self {
            formats: Vec::new(),
        }
    }

    pub fn write(mut self, formats: &[Representation]) -> Result<Self, String> {
        write_clipboard(formats).map_err(|error| error.to_string())?;
        self.formats = formats.to_vec();
        Ok(self)
    }

    pub fn finish(self) -> PasteOutcome {
        PasteOutcome::CopyOnly
    }

    pub async fn finish_sheet(
        self,
        _title: &str,
        _message: &str,
        _confirm: &str,
        _cancel: &str,
    ) -> PasteOutcome {
        PasteOutcome::CopyOnly
    }
}

pub struct SheetDialog;

impl SheetDialog {
    pub async fn confirm(_title: &str, _message: &str, _confirm: &str, _cancel: &str) -> bool {
        false
    }

    pub async fn edit(
        _title: &str,
        _confirm: &str,
        _cancel: &str,
        _placeholder: &str,
        _name: &str,
        _text: Option<&str>,
        _warning: Option<&str>,
    ) -> Option<(String, Option<String>)> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragResult {
    Cancelled,
    Delivered,
    CommandMove,
}

pub struct CardDrag;

impl CardDrag {
    pub fn capture(_window: &Window, _bounds: gpui::Bounds<gpui::Pixels>) -> Option<Self> {
        None
    }

    pub fn start(self, _export: &DragExport) -> Result<DragSession, ClipboardError> {
        Err(ClipboardError::ItemCreation)
    }
}

pub struct DragSession;

impl DragSession {
    pub async fn finish(self) -> DragResult {
        DragResult::Cancelled
    }
}

pub struct VerifiedUpdateFlow;

impl VerifiedUpdateFlow {
    pub fn has_feed(&self) -> bool {
        false
    }
    pub fn started(&self) -> bool {
        false
    }
    pub fn can_check(&self) -> bool {
        false
    }
    pub fn automatic(&self) -> bool {
        false
    }
    pub fn set_automatic(&self, _enabled: bool) -> Result<(), &'static str> {
        Ok(())
    }
    pub fn check(&self) -> Result<(), &'static str> {
        Err("updates are not available on this platform yet")
    }
}

impl PlatformCapabilities {
    pub fn sheet_presentation() -> u64 {
        static PRESENTATION: AtomicU64 = AtomicU64::new(0);
        PRESENTATION.load(Ordering::Relaxed)
    }

    pub fn sheet_display_bounds() -> Option<gpui::Bounds<gpui::Pixels>> {
        None
    }

    pub fn show_sheet(_window: &Window, _height: f32) -> Result<(), String> {
        static PRESENTATION: AtomicU64 = AtomicU64::new(0);
        PRESENTATION.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    pub fn hide_sheet(_window: &Window) -> Result<(), String> {
        static PRESENTATION: AtomicU64 = AtomicU64::new(0);
        PRESENTATION.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    pub fn relative_time(created_at_seconds: f64, now_seconds: f64, chinese: bool) -> String {
        let seconds = (now_seconds - created_at_seconds).round() as i64;
        let (value, unit, future) = if seconds == 0 {
            (0, "", false)
        } else if seconds > 0 {
            (seconds, "", false)
        } else {
            (-seconds, "", true)
        };
        if value == 0 {
            return if chinese {
                "现在".into()
            } else {
                "now".into()
            };
        }
        if value < 60 {
            return if chinese {
                if future {
                    format!("{value}秒钟后")
                } else {
                    format!("{value}秒钟前")
                }
            } else if future {
                format!("in {value} seconds")
            } else {
                format!("{value} seconds ago")
            };
        }
        let days = value / 86_400;
        if days == 1 {
            return if chinese {
                "昨天".into()
            } else {
                "yesterday".into()
            };
        }
        let hours = value / 3_600;
        if hours < 24 {
            return if chinese {
                format!("{hours}小时{}", if future { "后" } else { "前" })
            } else if future {
                format!("in {hours} hours")
            } else {
                format!("{hours} hours ago")
            };
        }
        let _ = unit;
        if chinese {
            format!("{days}天{}", if future { "后" } else { "前" })
        } else if future {
            format!("in {days} days")
        } else {
            format!("{days} days ago")
        }
    }

    pub fn install_application_icon() {}

    pub async fn confirm_file_copy(
        _title: String,
        _message: String,
        _copy: String,
        _keep: String,
        _cancel: String,
    ) -> Option<bool> {
        None
    }

    pub async fn edit_text(_title: String, _initial: String, _chinese: bool) -> Option<String> {
        None
    }

    pub async fn prompt_text(
        _title: &str,
        _initial: &str,
        _secure: bool,
        _chinese: bool,
    ) -> Option<String> {
        None
    }

    pub async fn choose_apps(_chinese: bool) -> Vec<String> {
        Vec::new()
    }

    pub fn show_urls(urls: &[String], reveal: bool) -> bool {
        let mut opened = false;
        for url in urls {
            let path = url.strip_prefix("file://").unwrap_or(url);
            let target = if reveal {
                Path::new(path).parent().unwrap_or(Path::new(path))
            } else {
                Path::new(path)
            };
            if open::that(target).is_ok() {
                opened = true;
            }
        }
        opened
    }

    pub fn present_manager(_window: &Window) {}
    pub fn dismiss_manager() {}
    pub fn remember_management_frame(_window: &Window) {}
    pub fn hide_welcome(_window: &Window) {}
    pub fn accessibility_is_trusted() -> bool {
        true
    }
    pub fn login_item_status() -> LoginItemStatus {
        LoginItemStatus::Disabled
    }
    pub fn set_login_item_enabled(_enabled: bool) -> Result<(), String> {
        Ok(())
    }
    pub fn open_login_items_settings() {}
    pub fn is_application_active() -> bool {
        true
    }

    pub async fn permission_guide(
        _permission: GuidedPermission,
        _labels: [String; 4],
        _executor: BackgroundExecutor,
    ) -> GuideOutcome {
        GuideOutcome::Finished
    }

    pub fn popup<T: Send + 'static>(
        _entries: Vec<MenuEntry<T>>,
    ) -> impl std::future::Future<Output = Option<T>> {
        std::future::ready(None)
    }

    pub fn menu_anchor(
        _window: &Window,
        _position: gpui::Point<gpui::Pixels>,
    ) -> Option<MenuAnchor> {
        None
    }

    pub fn popup_above<T: Send + 'static>(
        _entries: Vec<MenuEntry<T>>,
        _anchor: MenuAnchor,
    ) -> impl std::future::Future<Output = Option<T>> {
        std::future::ready(None)
    }

    pub fn select_next_menu_item(_direction: i32) {}

    pub fn set_update_agent_handler(
        _prepare: impl Fn() -> Result<(), String> + Send + Sync + 'static,
        _resume: impl Fn() + Send + Sync + 'static,
    ) {
    }

    pub fn start_updates(
        _database: &Path,
        _writable: bool,
        _status: Option<&StatusItem>,
    ) -> Option<async_channel::Receiver<()>> {
        None
    }

    pub fn updates() -> VerifiedUpdateFlow {
        VerifiedUpdateFlow
    }

    pub fn update_available() -> bool {
        false
    }

    pub fn check_for_updates() -> bool {
        false
    }

    pub fn begin_shake_drop(_window: &Window, _hover: Hover) {}

    pub fn shake_drop_accepted(_window: &Window) -> Option<bool> {
        None
    }

    pub fn end_sheet_drop(_window: &Window) {}

    #[cfg(feature = "native-smoke")]
    pub fn show_fixture_drop(_window: &Window) {}

    pub fn window(_window: &Window) -> Result<PlatformWindow, String> {
        Err("native windows are not available on this platform yet".into())
    }
}

fn preferences() -> &'static Mutex<Map<String, Value>> {
    static PREFS: OnceLock<Mutex<Map<String, Value>>> = OnceLock::new();
    PREFS.get_or_init(|| Mutex::new(load_preferences()))
}

fn preferences_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("wdrop")
        .join("rust-dev.json")
}

fn load_preferences() -> Map<String, Value> {
    std::fs::read_to_string(preferences_path())
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

fn save_preferences(map: &Map<String, Value>) {
    let path = preferences_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let value = Value::Object(map.clone());
    if let Ok(text) = serde_json::to_string_pretty(&value) {
        let _ = std::fs::write(path, text);
    }
}

fn read_value(key: &str) -> Option<Value> {
    preferences().lock().ok()?.get(key).cloned()
}

fn write_value(key: &str, value: Value) {
    if let Ok(mut prefs) = preferences().lock() {
        prefs.insert(key.to_owned(), value);
        save_preferences(&prefs);
    }
}

fn remove_value(key: &str) {
    if let Ok(mut prefs) = preferences().lock() {
        prefs.remove(key);
        save_preferences(&prefs);
    }
}

impl PlatformCapabilities {
    pub fn smoke_preferences_isolated() -> bool {
        false
    }
    pub fn isolate_smoke_preferences() {}
    pub fn clear_smoke_preferences() {
        if let Ok(mut prefs) = preferences().lock() {
            prefs.clear();
            save_preferences(&prefs);
        }
    }

    pub fn sync_preferences() -> bool {
        if let Ok(prefs) = preferences().lock() {
            save_preferences(&prefs);
        }
        true
    }

    pub fn preference_data(key: &str) -> Option<Vec<u8>> {
        let value = read_value(key)?;
        let array = value.as_array()?;
        Some(
            array
                .iter()
                .filter_map(Value::as_u64)
                .filter_map(|value| u8::try_from(value).ok())
                .collect(),
        )
    }

    pub fn set_preference_data(key: &str, value: &[u8]) {
        write_value(
            key,
            Value::Array(value.iter().map(|byte| Value::from(*byte)).collect()),
        );
    }

    pub fn preference_fields(key: &str) -> (String, String) {
        let value = read_value(key).unwrap_or(Value::Null);
        (
            value
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            value
                .get("baseURL")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        )
    }

    pub fn set_preference_fields(key: &str, model: &str, base_url: &str) {
        let mut fields = Map::new();
        fields.insert("model".into(), Value::String(model.to_owned()));
        fields.insert("baseURL".into(), Value::String(base_url.to_owned()));
        write_value(key, Value::Object(fields));
    }

    pub fn clipboard_preferences() -> RegisteredPreferenceDefaults {
        let mut prefs = RegisteredPreferenceDefaults::default();
        for (key, value) in [
            (
                PreferenceKey::RECORDS_CLIPBOARD,
                &mut prefs.records_clipboard,
            ),
            (
                PreferenceKey::CLIPBOARD_RECORDS_AUTO_GENERATED,
                &mut prefs.clipboard_records_auto_generated,
            ),
            (
                PreferenceKey::CLIPBOARD_MOVES_PASTED_TO_FRONT,
                &mut prefs.clipboard_moves_pasted_to_front,
            ),
            (
                PreferenceKey::FETCHES_LINK_TITLES,
                &mut prefs.fetches_link_titles,
            ),
        ] {
            if let Some(stored) = read_value(key).and_then(|value| value.as_bool()) {
                *value = stored;
            }
        }
        for (key, value) in [
            (
                PreferenceKey::CLIPBOARD_MAXIMUM_ITEM_SIZE_MB,
                &mut prefs.clipboard_maximum_item_size_mb,
            ),
            (
                PreferenceKey::CLIPBOARD_MAXIMUM_TOTAL_SIZE_MB,
                &mut prefs.clipboard_maximum_total_size_mb,
            ),
            (
                PreferenceKey::CLIPBOARD_MAXIMUM_ITEM_COUNT,
                &mut prefs.clipboard_maximum_item_count,
            ),
            (
                PreferenceKey::CLIPBOARD_RETENTION_DAYS,
                &mut prefs.clipboard_retention_days,
            ),
            (
                PreferenceKey::CLIPBOARD_SENSITIVE_RETENTION_HOURS,
                &mut prefs.clipboard_sensitive_retention_hours,
            ),
            (PreferenceKey::SHELF_IDLE_DAYS, &mut prefs.shelf_idle_days),
            (
                PreferenceKey::RECENTLY_DELETED_DAYS,
                &mut prefs.recently_deleted_days,
            ),
        ] {
            if let Some(stored) = read_value(key).and_then(|value| value.as_i64()) {
                *value = stored;
            }
        }
        if let Some(apps) = read_value(PreferenceKey::CLIPBOARD_IGNORED_APPS)
            .and_then(|value| value.as_array().cloned())
        {
            prefs.clipboard_ignored_apps = apps
                .into_iter()
                .filter_map(|value| value.as_str().map(str::to_owned))
                .collect();
        }
        prefs
    }

    pub fn opening_sheet_tab() -> Zone {
        let default_tab = Self::preference_string(PreferenceKey::SHEET_DEFAULT_TAB, "");
        let last_tab = Self::preference_string(PreferenceKey::SHEET_LAST_TAB, "");
        RegisteredPreferenceDefaults::opening_sheet_tab(
            Some(default_tab.as_str()),
            Some(last_tab.as_str()),
        )
    }

    pub fn sheet_card_size() -> SheetCardSize {
        let card_size = Self::preference_string(PreferenceKey::SHEET_CARD_SIZE, "");
        RegisteredPreferenceDefaults::card_size(Some(card_size.as_str()))
    }

    pub fn remember_sheet_tab(zone: Zone) {
        Self::set_preference_string(PreferenceKey::SHEET_LAST_TAB, zone.as_db_value());
    }

    pub fn prefers_simplified_chinese() -> bool {
        let locale = sys_locale::get_locale().unwrap_or_else(|| "en".into());
        let locale = locale.to_ascii_lowercase();
        locale.starts_with("zh-hans")
            || locale.starts_with("zh-cn")
            || locale.starts_with("zh-sg")
            || locale == "zh"
    }

    pub fn preference_bool(key: &str, fallback: bool) -> bool {
        read_value(key)
            .and_then(|value| value.as_bool())
            .unwrap_or(fallback)
    }

    pub fn preference_integer(key: &str, fallback: i64) -> i64 {
        read_value(key)
            .and_then(|value| value.as_i64())
            .unwrap_or(fallback)
    }

    pub fn preference_double(key: &str, fallback: f64) -> f64 {
        read_value(key)
            .and_then(|value| value.as_f64())
            .unwrap_or(fallback)
    }

    pub fn preference_string(key: &str, fallback: &str) -> String {
        read_value(key)
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_else(|| fallback.to_owned())
    }

    pub fn preference_strings(key: &str) -> Vec<String> {
        read_value(key)
            .and_then(|value| value.as_array().cloned())
            .map(|values| {
                values
                    .into_iter()
                    .filter_map(|value| value.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn set_preference_bool(key: &str, value: bool) {
        write_value(key, Value::Bool(value));
    }

    pub fn set_preference_integer(key: &str, value: i64) {
        write_value(key, Value::from(value));
    }

    pub fn set_preference_double(key: &str, value: f64) {
        write_value(key, Value::from(value));
    }

    pub fn set_preference_string(key: &str, value: &str) {
        write_value(key, Value::String(value.to_owned()));
    }

    pub fn set_preference_strings(key: &str, values: &[String]) {
        write_value(
            key,
            Value::Array(values.iter().cloned().map(Value::String).collect()),
        );
    }

    pub fn remove_preference(key: &str) {
        remove_value(key);
    }
}
