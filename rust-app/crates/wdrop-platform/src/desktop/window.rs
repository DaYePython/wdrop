use super::{Platform, native};
use crate::{ClipboardError, DragResult, Hover, Representation, backend};
use gpui::Window;
use std::sync::atomic::{AtomicU64, Ordering};

pub struct PromptFocus;

impl PromptFocus {
    pub fn capture(_window: &Window) -> Option<Self> {
        None
    }

    pub async fn restore(self) -> bool {
        false
    }
}

pub struct CardDrag;

impl CardDrag {
    pub fn capture(_window: &Window, _bounds: gpui::Bounds<gpui::Pixels>) -> Option<Self> {
        None
    }

    pub fn start(
        self,
        _formats: &[Representation],
        _references_only: bool,
    ) -> Result<DragSession, ClipboardError> {
        Err(ClipboardError::ItemCreation)
    }
}

pub struct DragSession;

impl DragSession {
    pub async fn leaves_sheet(&self) -> bool {
        false
    }

    pub async fn finish(self) -> DragResult {
        DragResult::Cancelled
    }
}

static SHEET_PRESENTATION: AtomicU64 = AtomicU64::new(0);

impl Platform {
    pub fn sheet_presentation() -> u64 {
        SHEET_PRESENTATION.load(Ordering::Relaxed)
    }

    pub fn sheet_display_bounds() -> Option<gpui::Bounds<gpui::Pixels>> {
        None
    }

    pub fn show_sheet(window: &Window, height: f32) -> Result<(), String> {
        SHEET_PRESENTATION.fetch_add(1, Ordering::Relaxed);
        native::show_sheet(window, height)
    }

    #[cfg(windows)]
    pub fn prepare_sheet(
        window: &Window,
        height: f32,
        activate: bool,
    ) -> Result<impl FnOnce() -> Result<(), String> + use<>, String> {
        let show = backend::prepare_sheet(window, height, activate)?;
        let presentation = SHEET_PRESENTATION
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        Ok(move || {
            if presentation != Self::sheet_presentation() {
                return Ok(());
            }
            show()
        })
    }

    pub fn hide_sheet(window: &Window) -> Result<(), String> {
        SHEET_PRESENTATION.fetch_add(1, Ordering::Relaxed);
        native::hide_sheet(window)
    }

    pub fn begin_sheet_dismissal(window: &Window) -> Result<(), String> {
        SHEET_PRESENTATION.fetch_add(1, Ordering::Relaxed);
        Self::end_sheet_drop(window);
        #[cfg(windows)]
        backend::begin_sheet_dismissal(window)?;
        Ok(())
    }

    pub fn finish_sheet_dismissal(window: &Window) -> Result<(), String> {
        #[cfg(windows)]
        return backend::finish_sheet_dismissal(window);
        #[cfg(not(windows))]
        native::hide_sheet(window)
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

    pub fn dismiss_manager() {}
    pub fn remember_management_frame(_window: &Window) {}
    pub fn hide_welcome(_window: &Window) {}

    pub fn select_next_menu_item(_direction: i32) {}

    pub fn begin_shake_drop(_window: &Window, _hover: Hover) {
        #[cfg(windows)]
        backend::begin_shake_drop();
    }

    pub fn shake_drop_accepted(_window: &Window) -> Option<bool> {
        #[cfg(windows)]
        {
            return backend::shake_drop_accepted();
        }
        #[cfg(not(windows))]
        None
    }

    pub fn end_sheet_drop(_window: &Window) {
        #[cfg(windows)]
        backend::end_shake_drop();
    }
}
