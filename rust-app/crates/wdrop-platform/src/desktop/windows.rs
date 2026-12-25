use super::Platform;
use crate::{
    DropCollection, DropEvent, Hover, IncomingDrop, MenuEntry, SendToRequest, StatusAction, backend,
};
use gpui::{Keystroke, Window};
use std::{cell::RefCell, time::Duration};

pub use backend::MenuAnchor;
pub(super) use backend::{hide_sheet, show_sheet};

impl Platform {
    pub fn drag_source() -> Option<(String, String)> {
        backend::drag_source()
    }

    pub fn install_application_icon() {
        backend::install_application_icon();
    }

    pub fn source_application_icon(
        source_app: &str,
    ) -> Option<(std::sync::Arc<gpui::RenderImage>, Option<gpui::Rgba>)> {
        backend::source_application_icon(source_app)
    }

    pub fn source_application_name(source_app: &str) -> Option<String> {
        backend::source_application_name(source_app)
    }

    pub fn present_manager(window: &Window) {
        backend::present_manager(window);
    }

    pub fn popup<T: Send + 'static>(
        entries: Vec<MenuEntry<T>>,
    ) -> impl std::future::Future<Output = Option<T>> {
        backend::popup(entries)
    }

    pub fn menu_anchor(window: &Window, position: gpui::Point<gpui::Pixels>) -> Option<MenuAnchor> {
        backend::menu_anchor(window, position)
    }

    pub fn popup_above<T: Send + 'static>(
        entries: Vec<MenuEntry<T>>,
        anchor: MenuAnchor,
    ) -> impl std::future::Future<Output = Option<T>> {
        backend::popup_above(entries, anchor)
    }

    pub fn popup_picker<T: Send + 'static>(
        entries: Vec<MenuEntry<T>>,
        _selected: Option<usize>,
        anchor: Option<MenuAnchor>,
    ) -> impl std::future::Future<Output = Option<T>> {
        async move {
            match anchor {
                Some(anchor) => backend::popup_above(entries, anchor).await,
                None => backend::popup(entries).await,
            }
        }
    }
}

const SHORTCUT_PREFERENCES: [&str; 3] = [
    "keyboardShortcuts.toggleSheet",
    "keyboardShortcuts.toggleShelf",
    "keyboardShortcuts.toggleLibrary",
];

pub struct StatusItem {
    tray: backend::Tray,
    drop: RefCell<Option<backend::DropRegistration>>,
}

impl StatusItem {
    pub fn install(
        chinese: bool,
        can_record: bool,
        callback: impl Fn(StatusAction) + Send + 'static,
    ) -> Result<Self, String> {
        let visible = Platform::preference_bool("general.statusItemVisible", true);
        let shortcuts = std::array::from_fn(|index| {
            let default = if index == 0 { "ctrl-shift-v" } else { "" };
            Platform::preference_string(SHORTCUT_PREFERENCES[index], default)
        });
        backend::Tray::install(chinese, can_record, visible, shortcuts, callback).map(|tray| Self {
            tray,
            drop: RefCell::default(),
        })
    }

    pub fn set_visible(&self, visible: bool) {
        self.tray.set_visible(visible);
        if self.tray.is_visible() == visible {
            Platform::set_preference_bool("general.statusItemVisible", visible);
        }
    }

    pub fn is_visible(&self) -> bool {
        self.tray.is_visible()
    }

    pub fn set_shortcut(&self, index: usize, key: Option<&Keystroke>) -> Result<(), String> {
        let preference = SHORTCUT_PREFERENCES.get(index).ok_or("无效的快捷键位置")?;
        self.tray.set_shortcut(index, key)?;
        Platform::set_preference_string(
            preference,
            &key.map(Keystroke::unparse).unwrap_or_default(),
        );
        Ok(())
    }

    pub fn shortcut_labels(&self) -> [String; 3] {
        self.tray.shortcut_labels()
    }

    pub fn set_classification_handler(&self, status: impl Fn() -> Option<&'static str> + 'static) {
        self.tray.set_classification(status().map(str::to_owned));
    }

    pub fn set_agent_status(&self, label: Option<&str>) {
        self.tray.set_agent(label.map(str::to_owned));
    }

    pub fn set_notice(&self, notice: Option<&str>) {
        self.tray.set_notice(notice.map(str::to_owned));
    }

    pub fn set_update_handler(&self, available: fn() -> bool, check: fn() -> bool) {
        self.tray.set_update_handler(available, check);
    }

    pub fn set_pause_duration(&self, duration: Option<Duration>) {
        self.tray.set_pause_duration(duration);
    }

    pub fn set_recording_state(&self, paused: bool, save_failed: bool) {
        self.tray.set_recording_state(paused, save_failed);
    }

    pub fn set_recording(&self, enabled: bool) {
        self.tray.set_recording(enabled);
    }

    pub fn offer_cut_undo(&self, undo: impl FnOnce() + Send + 'static) {
        self.tray.offer_cut_undo(undo);
    }

    pub fn set_import_cancel(&self, cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>) {
        self.tray.set_import_cancel(cancel);
    }

    pub fn install_imports(
        &mut self,
        import: impl Fn(IncomingDrop) -> bool + Send + Sync + 'static,
    ) {
        self.tray.set_import_handler(import);
    }

    pub fn attach_drop_receiver(
        &self,
        window: &Window,
        collections: impl Fn() -> Vec<DropCollection> + 'static,
    ) -> Result<(), String> {
        if self.drop.borrow().is_some() {
            return Ok(());
        }
        let hwnd = backend::native_hwnd(window)?;
        let registration = backend::DropRegistration::new(
            hwnd,
            self.tray.import_handler(),
            self.tray.drop_updates(),
            collections,
        )?;
        self.drop.replace(Some(registration));
        Ok(())
    }

    pub fn watch_shakes(&self, notify: impl Fn(Option<Hover>) + Send + Sync + 'static) {
        self.tray.watch_shakes(notify);
    }

    pub fn watch_drop_updates(&self, notify: impl Fn(DropEvent) + Send + Sync + 'static) {
        self.tray.watch_drops(notify);
    }

    pub fn set_send_to_handler(&self, handler: impl Fn(SendToRequest) + Send + Sync + 'static) {
        self.tray.set_send_to_handler(handler);
    }
}

impl Drop for StatusItem {
    fn drop(&mut self) {
        self.drop.get_mut().take();
    }
}
