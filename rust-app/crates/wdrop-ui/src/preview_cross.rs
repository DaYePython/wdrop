//! Non-macOS Quick Look placeholder.
//!
//! The in-app preview panel is still macOS-only.  Keeping the same small API lets
//! the GPUI Sheet compile and run on Windows/Linux until a native preview backend
//! is added.

use super::*;

#[derive(Default)]
pub(super) struct QuickLook;

impl SheetWindow {
    pub(super) fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        self.quick_look = None;
        cx.notify();
    }

    pub(super) fn follow_preview(&mut self, _window: &Window, _cx: &mut Context<Self>) {}
}
