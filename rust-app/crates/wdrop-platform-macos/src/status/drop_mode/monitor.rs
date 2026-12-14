use super::*;
use block2::RcBlock;
use objc2_app_kit::NSPasteboardNameDrag;
use std::ptr::NonNull;

pub(super) struct Monitor(Retained<AnyObject>);
impl Drop for Monitor {
    fn drop(&mut self) {
        // SAFETY: AppKit returned this token when we installed the monitor.
        unsafe { NSEvent::removeMonitor(&self.0) }
    }
}

impl Monitor {
    pub(super) fn install(notify: impl Fn(Option<Hover>) + 'static) -> Option<Self> {
        // SAFETY: the named drag board is available on all supported systems.
        let board = NSPasteboard::pasteboardWithName(unsafe { NSPasteboardNameDrag });
        let detector = RefCell::new(DragShake::default());
        let callback = RcBlock::new(move |event: NonNull<NSEvent>| {
            // SAFETY: NSEvent delivers a borrowed event on the main thread.
            let event = unsafe { event.as_ref() };
            let mut shake = detector.borrow_mut();
            match event.r#type() {
                NSEventType::LeftMouseDown => shake.down(board.changeCount()),
                NSEventType::LeftMouseDragged => {
                    if shake.drag(
                        board.changeCount(),
                        NSEvent::mouseLocation().x,
                        event.timestamp(),
                    ) {
                        notify(Some(Hover::read(&board)));
                    }
                }
                NSEventType::LeftMouseUp => {
                    if shake.up() {
                        notify(None);
                    }
                }
                _ => {}
            }
        });
        let mask =
            NSEventMask::LeftMouseDown | NSEventMask::LeftMouseDragged | NSEventMask::LeftMouseUp;
        NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &callback).map(Self)
    }
}
