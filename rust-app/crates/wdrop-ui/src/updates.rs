use gpui::{App, AppContext, Entity, Global};
use gpui_updater::Updater;
use std::path::Path;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::{
    automatic, check_manually, create, install, prompt_open, remind_later, set_automatic, skip,
    status,
};

struct UpdateRuntime {
    // Keep the driver alive even when Settings and the tray are closed.
    _updater: Entity<Updater>,
    #[cfg(windows)]
    state: windows::Preferences,
}

impl Global for UpdateRuntime {}

#[cfg(target_os = "macos")]
pub(crate) fn create(database: &Path, cx: &mut App) -> Option<Entity<Updater>> {
    use wdrop_platform::SparkleUpdateDriver;

    let driver = SparkleUpdateDriver::new(database, true);
    Some(cx.new(|cx| Updater::with_driver(driver, cx)))
}

#[cfg(target_os = "linux")]
pub(crate) fn create(_database: &Path, _cx: &mut App) -> Option<Entity<Updater>> {
    None
}

pub(crate) fn register(cx: &mut App, updater: Entity<Updater>) {
    cx.set_global(UpdateRuntime {
        _updater: updater.clone(),
        #[cfg(windows)]
        state: windows::Preferences::load(),
    });
    cx.observe(&updater, |entity, cx| {
        #[cfg(windows)]
        windows::update_status(entity, cx);
        #[cfg(not(windows))]
        let _ = entity;
        cx.refresh_windows();
    })
    .detach();
    #[cfg(windows)]
    windows::schedule(updater, cx);
}
