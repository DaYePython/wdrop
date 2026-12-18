use super::StatusItem;
use crate::{DropCollection, Hover, IncomingDrop};
use gpui::Window;
use std::sync::{Arc, atomic::AtomicBool};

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
}
