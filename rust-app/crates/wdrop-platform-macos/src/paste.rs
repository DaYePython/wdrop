mod dialog;
pub use dialog::SheetDialog;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSApplication, NSPasteboard, NSWorkspace};
use objc2_core_graphics::{CGEvent, CGEventFlags, CGEventSource, CGEventSourceStateID};
use wdrop_domain::Representation;

use crate::clipboard::write_to_pasteboard;

const KEY_V_ANSI: u16 = 9;

pub use wdrop_platform_api::PasteOutcome;

/// Dropping the UI's pending task cancels this single-use request.
pub struct PasteRequest {
    #[cfg(feature = "native-smoke")]
    fixture: Option<std::rc::Rc<PasteFixture>>,
    target_pid: Option<i32>,
    pasteboard_count: isize,
    private_board: Option<Retained<NSPasteboard>>,
}

#[cfg(feature = "native-smoke")]
pub struct PasteFixture {
    pub target: i32,
    pub trusted: std::cell::Cell<bool>,
    pub secure: std::cell::Cell<bool>,
    /// A controlled AppKit receiver can consume the real key event on its own named board.
    pub deliver: Option<Box<dyn Fn()>>,
}

fn frontmost() -> Option<i32> {
    NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|app| app.processIdentifier())
}

impl PasteRequest {
    /// Named boards are copy-only unless a native smoke receiver is explicitly attached.
    pub fn prepare(private_board: Option<Retained<NSPasteboard>>) -> Self {
        let pasteboard_count = private_board.as_ref().map_or_else(
            || NSPasteboard::generalPasteboard().changeCount(),
            |board| board.changeCount(),
        );
        Self {
            #[cfg(feature = "native-smoke")]
            fixture: None,
            target_pid: frontmost(),
            pasteboard_count,
            private_board,
        }
    }

    #[cfg(feature = "native-smoke")]
    pub fn with_fixture(mut self, receiver: Option<std::rc::Rc<PasteFixture>>) -> Self {
        if self.private_board.is_some() {
            self.fixture = receiver;
        }
        self
    }

    fn board(&self) -> Retained<NSPasteboard> {
        self.private_board
            .clone()
            .unwrap_or_else(NSPasteboard::generalPasteboard)
    }

    pub fn write(mut self, formats: &[Representation]) -> Result<Self, String> {
        let board = self.board();
        if !self.still_current(frontmost(), false, board.changeCount()) {
            return Err("Paste target or clipboard changed".into());
        }
        write_to_pasteboard(&board, formats).map_err(|error| error.to_string())?;
        self.pasteboard_count = board.changeCount();
        Ok(self)
    }

    pub fn write_copy(mut self, formats: &[Representation]) -> Result<Self, String> {
        let board = self.board();
        write_to_pasteboard(&board, formats).map_err(|error| error.to_string())?;
        self.pasteboard_count = board.changeCount();
        Ok(self)
    }

    /// Called on the main thread after the UI has yielded focus to the target.
    pub fn finish(self) -> PasteOutcome {
        self.attempt(false).unwrap_or(PasteOutcome::CopyOnly)
    }

    pub async fn finish_sheet(
        self,
        title: &str,
        message: &str,
        confirm: &str,
        cancel: &str,
    ) -> PasteOutcome {
        if let Some(result) = self.attempt(false) {
            return result;
        }
        if !SheetDialog::confirm(title, message, confirm, cancel).await {
            return PasteOutcome::Cancelled;
        }
        // Allow the original secure field to regain key focus after dismissing the panel.
        gpui::Timer::after(std::time::Duration::from_millis(100)).await;
        self.attempt(true).unwrap_or(PasteOutcome::Cancelled)
    }

    fn permissions(&self) -> (bool, bool) {
        #[cfg(feature = "native-smoke")]
        if let Some(fixture) = &self.fixture {
            return (fixture.trusted.get(), fixture.secure.get());
        }
        if self.private_board.is_some() {
            return (false, false);
        }
        (accessibility_trusted(), secure_input_enabled())
    }

    // None requests consent. Each attempt reads current focus, board and permissions.
    fn attempt(&self, confirmed: bool) -> Option<PasteOutcome> {
        let Some(mtm) = MainThreadMarker::new() else {
            return Some(PasteOutcome::CopyOnly);
        };
        let Some(target_pid) = self.target_pid else {
            return Some(PasteOutcome::CopyOnly);
        };
        if target_pid == std::process::id() as i32 {
            return Some(PasteOutcome::CopyOnly);
        }
        if !self.still_current(
            frontmost(),
            NSApplication::sharedApplication(mtm).keyWindow().is_some(),
            self.board().changeCount(),
        ) {
            return Some(PasteOutcome::Cancelled);
        }
        let (trusted, secure) = self.permissions();
        if !trusted {
            return Some(if confirmed {
                PasteOutcome::Cancelled
            } else {
                PasteOutcome::CopyOnly
            });
        }
        if secure && !confirmed {
            return None;
        }
        #[cfg(feature = "native-smoke")]
        if let Some(fixture) = &self.fixture {
            if fixture.target != target_pid {
                return Some(PasteOutcome::Cancelled);
            }
            if let Some(deliver) = &fixture.deliver {
                deliver();
                return Some(PasteOutcome::Pasted);
            }
            if !accessibility_trusted() || secure_input_enabled() {
                return Some(PasteOutcome::Cancelled);
            }
        }
        if let Err(error) = post_command_v(target_pid) {
            eprintln!("Automatic paste failed: {error}");
            return Some(PasteOutcome::CopyOnly);
        }
        Some(PasteOutcome::Pasted)
    }

    fn still_current(&self, foreground: Option<i32>, has_window: bool, count: isize) -> bool {
        !has_window && self.target_pid == foreground && self.pasteboard_count == count
    }
}

fn post_command_v(target_pid: i32) -> Result<(), &'static str> {
    let source =
        CGEventSource::new(CGEventSourceStateID::CombinedSessionState).ok_or("no event source")?;
    let down = CGEvent::new_keyboard_event(Some(&source), KEY_V_ANSI, true)
        .ok_or("cannot create key event")?;
    let up = CGEvent::new_keyboard_event(Some(&source), KEY_V_ANSI, false)
        .ok_or("cannot create key event")?;
    for event in [down, up] {
        CGEvent::set_flags(Some(&event), CGEventFlags::MaskCommand);
        CGEvent::post_to_pid(target_pid, Some(&event));
    }
    Ok(())
}

pub(crate) fn accessibility_trusted() -> bool {
    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXIsProcessTrusted() -> bool;
    }
    // SAFETY: The system's read-only authorization query takes no arguments.
    unsafe { AXIsProcessTrusted() }
}

fn secure_input_enabled() -> bool {
    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn IsSecureEventInputEnabled() -> bool;
    }
    // SAFETY: Carbon's read-only secure input query takes no arguments.
    unsafe { IsSecureEventInputEnabled() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_paste_requires_the_same_target_and_payload_after_dismissal() {
        let request = PasteRequest {
            #[cfg(feature = "native-smoke")]
            fixture: None,
            target_pid: Some(42),
            pasteboard_count: 9,
            private_board: None,
        };
        assert!(request.still_current(Some(42), false, 9));
        assert!(!request.still_current(Some(41), false, 9));
        assert!(!request.still_current(None, false, 9));
        assert!(!request.still_current(Some(42), true, 9));
        assert!(!request.still_current(Some(42), false, 10));
    }
}
