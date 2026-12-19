use super::Platform;
use crate::{MenuEntry, StatusAction};
use gpui::{Keystroke, Window};
use std::time::Duration;

pub struct MenuAnchor;

pub(super) fn show_sheet(_window: &Window, _height: f32) -> Result<(), String> {
    Ok(())
}

pub(super) fn hide_sheet(_window: &Window) -> Result<(), String> {
    Ok(())
}

impl Platform {
    pub fn install_application_icon() {}

    pub fn source_application_icon(
        _source_app: &str,
    ) -> Option<(std::sync::Arc<gpui::RenderImage>, Option<gpui::Rgba>)> {
        None
    }

    pub fn source_application_name(_source_app: &str) -> Option<String> {
        None
    }

    pub fn present_manager(_window: &Window) {}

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

    pub fn popup_picker<T: Send + 'static>(
        _entries: Vec<MenuEntry<T>>,
        _selected: Option<usize>,
        _anchor: Option<MenuAnchor>,
    ) -> impl std::future::Future<Output = Option<T>> {
        std::future::ready(None)
    }
}

pub struct StatusItem;

impl StatusItem {
    pub fn install(
        _chinese: bool,
        _can_record: bool,
        _callback: impl Fn(StatusAction) + Send + 'static,
    ) -> Result<Self, String> {
        Err("当前平台不支持系统托盘".into())
    }

    pub fn set_visible(&self, _visible: bool) {}

    pub fn is_visible(&self) -> bool {
        false
    }

    pub fn set_shortcut(&self, _index: usize, _key: Option<&Keystroke>) -> Result<(), String> {
        Err("当前平台不支持全局快捷键".into())
    }

    pub fn shortcut_labels(&self) -> [String; 3] {
        Default::default()
    }

    pub fn set_classification_handler(&self, _status: impl Fn() -> Option<&'static str> + 'static) {
    }
    pub fn set_agent_status(&self, _label: Option<&str>) {}
    pub fn set_notice(&self, _notice: Option<&str>) {}
    pub fn set_pause_duration(&self, _duration: Option<Duration>) {}
    pub fn set_recording_state(&self, _paused: bool, _save_failed: bool) {}
    pub fn set_recording(&self, _enabled: bool) {}
}
