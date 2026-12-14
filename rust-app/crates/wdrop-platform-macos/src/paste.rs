use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSApplication, NSPasteboard, NSWorkspace};
use objc2_core_graphics::{CGEvent, CGEventFlags, CGEventSource, CGEventSourceStateID};
use wdrop_persistence::Representation;

use crate::clipboard::write_to_pasteboard;

const KEY_V_ANSI: u16 = 9;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteOutcome {
    Pasted,
    CopyOnly,
    Cancelled,
}

/// Dropping the UI's pending task cancels this single-use request.
pub struct PasteRequest {
    target_pid: Option<i32>,
    pasteboard_count: isize,
    private_board: Option<Retained<NSPasteboard>>,
}

fn frontmost() -> Option<i32> {
    NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|app| app.processIdentifier())
}

impl PasteRequest {
    /// Named boards support capture and replay but can never trigger a system paste.
    pub fn prepare(private_board: Option<Retained<NSPasteboard>>) -> Self {
        let pasteboard_count = private_board.as_ref().map_or_else(
            || NSPasteboard::generalPasteboard().changeCount(),
            |board| board.changeCount(),
        );
        Self {
            target_pid: frontmost(),
            pasteboard_count,
            private_board,
        }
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

    /// Called on the main thread after the UI has yielded focus to the target.
    pub fn finish(self) -> PasteOutcome {
        let Some(mtm) = MainThreadMarker::new() else {
            return PasteOutcome::CopyOnly;
        };
        let Some(target_pid) = self.target_pid else {
            return PasteOutcome::CopyOnly;
        };
        if target_pid == std::process::id() as i32 {
            return PasteOutcome::CopyOnly;
        }
        if !self.still_current(
            frontmost(),
            NSApplication::sharedApplication(mtm).keyWindow().is_some(),
            self.board().changeCount(),
        ) {
            return PasteOutcome::Cancelled;
        }
        if self.private_board.is_some() || !accessibility_trusted() || secure_input_enabled() {
            return PasteOutcome::CopyOnly;
        }
        if let Err(error) = post_command_v(target_pid) {
            eprintln!("Automatic paste failed: {error}");
            return PasteOutcome::CopyOnly;
        }
        PasteOutcome::Pasted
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
