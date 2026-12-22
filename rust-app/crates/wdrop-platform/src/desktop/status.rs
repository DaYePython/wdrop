#[cfg(not(windows))]
use super::StatusItem;
#[cfg(not(windows))]
use crate::{DropCollection, DropEvent, Hover, IncomingDrop, SendToRequest};
#[cfg(not(windows))]
use gpui::Window;
#[cfg(not(windows))]
use std::sync::{Arc, atomic::AtomicBool};

#[cfg(not(windows))]
impl StatusItem {
    pub fn offer_cut_undo(&self, _undo: impl FnOnce() + 'static) {}
    pub fn set_import_cancel(&self, _cancel: Option<Arc<AtomicBool>>) {}
    pub fn install_imports(&mut self, _import: impl Fn(IncomingDrop) -> bool + 'static) {}
    pub fn attach_drop_receiver(
        &self,
        _window: &Window,
        _collections: impl Fn() -> Vec<DropCollection> + 'static,
    ) -> Result<(), String> {
        Err("当前平台不支持原生拖放".into())
    }
    pub fn watch_shakes(&self, _notify: impl Fn(Option<Hover>) + 'static) {}
    pub fn watch_drop_updates(&self, _notify: impl Fn(DropEvent) + 'static) {}
    pub fn set_send_to_handler(&self, _handler: impl Fn(SendToRequest) + 'static) {}
}
