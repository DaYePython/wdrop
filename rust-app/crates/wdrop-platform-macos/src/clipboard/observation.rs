use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, sel,
};
use objc2_app_kit::{
    NSPasteboard, NSRunningApplication, NSWorkspace, NSWorkspaceApplicationKey,
    NSWorkspaceDidDeactivateApplicationNotification, NSWorkspaceDidWakeNotification,
    NSWorkspaceSessionDidBecomeActiveNotification, NSWorkspaceSessionDidResignActiveNotification,
    NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNotification, NSNotificationCenter, NSObject, ns_string,
};
use std::{cell::Cell, rc::Rc};

const SLEEP: u8 = 1;
const SESSION: u8 = 2;
const LOCK: u8 = 4;

#[derive(Default)]
pub(super) struct Changes {
    count: Cell<Option<isize>>,
    suspended: Cell<u8>,
    source: Cell<Option<(isize, Retained<NSRunningApplication>)>>,
}

impl Changes {
    pub fn configure(&self, enabled: bool, current: impl FnOnce() -> isize) {
        if !enabled {
            self.count.set(None);
            self.source.set(None);
        } else if self.count.get().is_none() {
            self.source.set(None);
            self.count.set(Some(current()));
        }
    }

    pub fn reset(&self, current: impl FnOnce() -> isize) {
        if self.count.get().is_some() && self.suspended.get() == 0 {
            self.source.set(None);
            self.count.set(Some(current()));
        }
    }

    pub fn next(&self, current: impl FnOnce() -> isize) -> Option<isize> {
        if self.suspended.get() != 0 {
            return None;
        }
        let previous = self.count.get()?;
        let count = current();
        self.count.set(Some(count));
        (count != previous).then_some(count)
    }

    pub fn is_current(&self, count: isize) -> bool {
        self.suspended.get() == 0 && self.count.get() == Some(count)
    }

    fn leaving(&self, board: &NSPasteboard, app: Retained<NSRunningApplication>) {
        let Some(previous) = self.count.get() else {
            return;
        };
        if self.suspended.get() != 0 {
            return;
        }
        let count = board.changeCount();
        if count == previous {
            return;
        }
        // The first app to leave after this copy owns it. A second switch
        // before polling must not attribute that same change to the next app.
        let source = self.source.take().filter(|(seen, _)| *seen == count);
        self.source.set(source.or(Some((count, app))));
    }

    pub fn source(&self, count: isize) -> Option<Retained<NSRunningApplication>> {
        self.source
            .take()
            .filter(|(seen, _)| *seen == count)
            .map(|(_, app)| app)
            .or_else(|| NSWorkspace::sharedWorkspace().frontmostApplication())
    }

    fn transition(&self, reason: u8, suspend: bool, board: &NSPasteboard) {
        let before = self.suspended.get();
        let after = if suspend {
            before | reason
        } else {
            before & !reason
        };
        self.suspended.set(after);
        if before != 0 && after == 0 {
            // Snapshot the baseline at the notification, never at the next poll.
            self.reset(|| board.changeCount());
        }
    }
}

struct State {
    board: Retained<NSPasteboard>,
    changes: Rc<Changes>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = State]
    #[name = "WdropClipboardObserver"]
    struct Observer;

    impl Observer {
        #[unsafe(method(applicationLeft:))]
        fn application_left(&self, notification: &NSNotification) {
            // SAFETY: This notification supplies the outgoing application under
            // the workspace key. Check its class before reading any properties.
            let key = unsafe { NSWorkspaceApplicationKey };
            if let Some(app) = notification.userInfo().and_then(|info| info.objectForKey(key))
                .and_then(|app| app.downcast::<NSRunningApplication>().ok()) {
                let state = self.ivars();
                state.changes.leaving(&state.board, app);
            }
        }

        #[unsafe(method(systemChanged:))]
        fn system_changed(&self, notification: &NSNotification) {
            let name = notification.name();
            // SAFETY: These workspace names are available on all supported systems.
            let (reason, suspend) = unsafe {
                if &*name == NSWorkspaceWillSleepNotification { (SLEEP, true) }
                else if &*name == NSWorkspaceDidWakeNotification { (SLEEP, false) }
                else if &*name == NSWorkspaceSessionDidResignActiveNotification { (SESSION, true) }
                else if &*name == NSWorkspaceSessionDidBecomeActiveNotification { (SESSION, false) }
                else if &*name == ns_string!("com.apple.screenIsLocked") { (LOCK, true) }
                else if &*name == ns_string!("com.apple.screenIsUnlocked") { (LOCK, false) }
                else { return; }
            };
            let state = self.ivars();
            state.changes.transition(reason, suspend, &state.board);
        }
    }
);

pub(super) struct Observation {
    observer: Retained<Observer>,
    workspace: Retained<NSNotificationCenter>,
    distributed: Retained<NSDistributedNotificationCenter>,
}

impl Observation {
    pub fn new(mtm: MainThreadMarker, board: Retained<NSPasteboard>, changes: Rc<Changes>) -> Self {
        let target = Observer::alloc(mtm).set_ivars(State { board, changes });
        let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
        let distributed = NSDistributedNotificationCenter::defaultCenter();
        // SAFETY: Both centers deliver these notifications on the main thread.
        // The observer owns its state and is unregistered before release.
        unsafe {
            let observer: Retained<Observer> = msg_send![super(target), init];
            workspace.addObserver_selector_name_object(
                &observer,
                sel!(applicationLeft:),
                Some(NSWorkspaceDidDeactivateApplicationNotification),
                None,
            );
            for name in [
                NSWorkspaceWillSleepNotification,
                NSWorkspaceDidWakeNotification,
                NSWorkspaceSessionDidResignActiveNotification,
                NSWorkspaceSessionDidBecomeActiveNotification,
            ] {
                workspace.addObserver_selector_name_object(
                    &observer,
                    sel!(systemChanged:),
                    Some(name),
                    None,
                );
            }
            for name in [
                ns_string!("com.apple.screenIsLocked"),
                ns_string!("com.apple.screenIsUnlocked"),
            ] {
                distributed.addObserver_selector_name_object(
                    &observer,
                    sel!(systemChanged:),
                    Some(name),
                    None,
                );
            }
            Self {
                observer,
                workspace,
                distributed,
            }
        }
    }
}

impl Drop for Observation {
    fn drop(&mut self) {
        // SAFETY: This is the same observer registered with both centers above.
        unsafe {
            self.workspace.removeObserver(&self.observer);
            self.distributed.removeObserver(&self.observer);
        }
    }
}
