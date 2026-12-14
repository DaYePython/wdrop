mod shortcuts;

use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    rc::{Rc, Weak},
    time::Duration,
};

use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained, runtime::AnyObject, sel,
};
use objc2_app_kit::{
    NSApplication, NSCellImagePosition, NSEventMask, NSEventModifierFlags, NSEventType, NSImage,
    NSMenu, NSMenuItem, NSSquareStatusItemLength, NSStatusBar, NSStatusBarButton, NSStatusItem,
    NSStatusItemBehavior, NSVariableStatusItemLength,
};
use objc2_foundation::{NSData, NSObject, NSPoint, NSSize, NSString, ns_string};
use shortcuts::Shortcuts;

use crate::PlatformCapabilities;

const STATUS_ITEM_VISIBLE: &str = "general.statusItemVisible";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusAction {
    ToggleSheet,
    OpenSheet,
    OpenShelf,
    OpenLibrary,
    OpenManagement,
    OpenSettings,
    Pause(Option<Duration>),
    Resume,
    RetrySaving,
    Quit,
}

struct StatusState {
    callback: Box<dyn Fn(StatusAction)>,
    paused: Cell<bool>,
    save_failed: Cell<bool>,
    can_record: bool,
    recording: Cell<bool>,
    chinese: bool,
    shortcuts: RefCell<Shortcuts>,
}

// Carbon dispatches keyboard shortcuts on the application's main event loop.
// The global-hotkey handler can only be installed once, while the UI may be recreated.
thread_local! {
    static CURRENT: RefCell<Weak<StatusState>> = const { RefCell::new(Weak::new()) };
}

fn handle_shortcut(event: GlobalHotKeyEvent) {
    if event.state() == HotKeyState::Pressed
        && let Some(state) = CURRENT.with_borrow(Weak::upgrade)
    {
        let action = state.shortcuts.borrow().action(event.id());
        if let Some(action) = action {
            (state.callback)(action);
        }
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Rc<StatusState>]
    #[name = "WdropRustStatusTarget"]
    struct StatusTarget;

    impl StatusTarget {
        #[unsafe(method(statusClicked:))]
        fn status_clicked(&self, sender: &NSStatusBarButton) {
            let state = self.ivars().clone();
            let event = NSApplication::sharedApplication(self.mtm()).currentEvent();
            let menu_click = event.is_some_and(|event| {
                event.r#type() == NSEventType::RightMouseUp
                    || event.modifierFlags().contains(NSEventModifierFlags::Control)
            });
            if !menu_click {
                (state.callback)(StatusAction::ToggleSheet);
                return;
            }
            let menu = self.menu();
            // AppKit runs a nested event loop while tracking the menu.
            state.shortcuts.borrow_mut().suspend();
            menu.popUpMenuPositioningItem_atLocation_inView(None, NSPoint::ZERO, Some(sender));
            state.shortcuts.borrow_mut().restore();
        }

        #[unsafe(method(chooseAction:))]
        fn choose_action(&self, sender: &NSMenuItem) {
            let action = match sender.tag() {
                1 => StatusAction::OpenSheet,
                2 => StatusAction::Pause(Some(Duration::from_secs(300))),
                3 => StatusAction::Pause(Some(Duration::from_secs(3600))),
                4 => StatusAction::Pause(None),
                5 => StatusAction::Resume,
                6 => StatusAction::Quit,
                7 => StatusAction::OpenManagement,
                8 => StatusAction::OpenSettings,
                9 => StatusAction::RetrySaving,
                _ => return,
            };
            (self.ivars().callback)(action);
        }

        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe_value_for_key_path(
            &self,
            key_path: Option<&NSString>,
            object: *mut AnyObject,
            _change: *mut AnyObject,
            _context: *mut c_void,
        ) {
            if key_path.is_some_and(|key| key.to_string() == "visible") && !object.is_null() {
                // SAFETY: AppKit sends the observed NSStatusItem for its `visible` key.
                let visible: bool = unsafe { msg_send![object, isVisible] };
                PlatformCapabilities::set_preference_bool(STATUS_ITEM_VISIBLE, visible);
            }
        }
    }
);

impl StatusTarget {
    fn menu(&self) -> Retained<NSMenu> {
        let mtm = self.mtm();
        let state = self.ivars();
        let menu = NSMenu::new(mtm);
        let text = |en, zh| NSString::from_str(if state.chinese { zh } else { en });
        let add = |tag, en, zh, key| {
            // SAFETY: The menu is used synchronously while this target is alive.
            // All items have the chooseAction: selector and an NSMenuItem sender.
            let item = unsafe {
                let item = menu.addItemWithTitle_action_keyEquivalent(
                    &text(en, zh),
                    Some(sel!(chooseAction:)),
                    &NSString::from_str(key),
                );
                item.setTarget(Some(self));
                item
            };
            item.setTag(tag);
            item
        };
        let open = add(1, "Open Sheet", "打开底部栏", "");
        state.shortcuts.borrow().apply_sheet_to_menu(&open);
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add(7, "Manager & Settings", "管理与设置", "");
        add(8, "Settings", "设置", ",").setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        menu.addItem(&NSMenuItem::sectionHeaderWithTitle(
            &text("Clipboard History", "剪贴板记录"),
            mtm,
        ));
        if state.save_failed.get() {
            let failure = NSMenuItem::sectionHeaderWithTitle(
                &text("Can't Save · Recording Paused", "暂时无法保存 · 已暂停记录"),
                mtm,
            );
            failure.setToolTip(Some(&text(
                "Pending items are kept. Free up disk space or reconnect the storage, then retry.",
                "待保存的内容已保留。请腾出磁盘空间或重新连接存储设备，然后重试。",
            )));
            menu.addItem(&failure);
            add(9, "Retry Saving", "重试保存", "");
        }
        if !state.can_record {
            menu.addItem(&NSMenuItem::sectionHeaderWithTitle(
                &text("Read Only", "只读"),
                mtm,
            ));
        } else if !state.recording.get() {
            menu.addItem(&NSMenuItem::sectionHeaderWithTitle(
                &text("Recording Off", "记录已关闭"),
                mtm,
            ));
        } else if state.paused.get() {
            add(5, "Resume Recording", "恢复记录", "");
        } else {
            add(2, "Pause for 5 Minutes", "暂停 5 分钟", "");
            add(3, "Pause for 1 Hour", "暂停 1 小时", "");
            add(4, "Pause Until Resumed", "暂停，直到手动恢复", "");
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add(6, "Quit wdrop-dev", "退出 wdrop-dev", "q");
        menu
    }
}

pub struct StatusItem {
    item: Retained<NSStatusItem>,
    target: Retained<StatusTarget>,
}

impl StatusItem {
    pub fn install(
        chinese: bool,
        can_record: bool,
        callback: impl Fn(StatusAction) + 'static,
    ) -> Result<Self, String> {
        let mtm = MainThreadMarker::new().ok_or("Status item requires the main thread")?;
        let bar = NSStatusBar::systemStatusBar();
        let item = bar.statusItemWithLength(NSSquareStatusItemLength);
        let Some(button) = item.button(mtm) else {
            bar.removeStatusItem(&item);
            return Err("AppKit did not create a status button".into());
        };
        GlobalHotKeyEvent::set_event_handler(Some(handle_shortcut));
        let state = Rc::new(StatusState {
            callback: Box::new(callback),
            paused: Cell::new(false),
            save_failed: Cell::new(false),
            can_record,
            recording: Cell::new(true),
            chinese,
            shortcuts: RefCell::new(Shortcuts::load(mtm)),
        });
        CURRENT.replace(Rc::downgrade(&state));
        let target = StatusTarget::alloc(mtm).set_ivars(state);
        // SAFETY: The superclass is NSObject and the ivars have already been set.
        let target: Retained<StatusTarget> = unsafe { msg_send![super(target), init] };
        item.setBehavior(NSStatusItemBehavior::RemovalAllowed);
        item.setAutosaveName(Some(&NSString::from_str(
            "com.yepyeel.wdrop.rust.statusItem",
        )));
        // SAFETY: The target remains retained by `StatusItem` until Drop, which removes the
        // observation before releasing it. AppKit reports user and programmatic visibility.
        unsafe {
            let _: () = msg_send![
                &item,
                addObserver: &*target,
                forKeyPath: ns_string!("visible"),
                options: 1usize,
                context: std::ptr::null_mut::<c_void>()
            ];
        }
        item.setVisible(PlatformCapabilities::preference_bool(
            STATUS_ITEM_VISIBLE,
            item.isVisible(),
        ));
        let icon =
            include_str!("../../../../wdrop/Assets.xcassets/MenuBarIcon.imageset/MenuBarIcon.svg")
                .replace("currentColor", "#ff9500");
        if let Some(image) =
            NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(icon.as_bytes()))
        {
            image.setSize(NSSize::new(20., 20.));
            image.setTemplate(false);
            button.setImage(Some(&image));
        } else {
            button.setTitle(ns_string!("W"));
        }
        button.setToolTip(Some(ns_string!("wdrop-dev")));
        // SAFETY: The target implements statusClicked: and is retained until Drop.
        unsafe {
            button.setTarget(Some(&target));
            button.setAction(Some(sel!(statusClicked:)));
        }
        button.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
        PlatformCapabilities::set_preference_bool(STATUS_ITEM_VISIBLE, item.isVisible());
        Ok(Self { item, target })
    }

    pub fn set_visible(&self, visible: bool) {
        self.item.setVisible(visible);
        PlatformCapabilities::set_preference_bool(STATUS_ITEM_VISIBLE, self.item.isVisible());
    }

    pub fn is_visible(&self) -> bool {
        self.item.isVisible()
    }

    /// Slots 0, 1 and 2 open Sheet, Shelf and Library. `None` clears a binding.
    pub fn set_shortcut(&self, index: usize, key: Option<&gpui::Keystroke>) -> Result<(), String> {
        self.target
            .ivars()
            .shortcuts
            .borrow_mut()
            .set(index, key, self.target.mtm())
    }

    /// Menu symbols in Sheet, Shelf, Library order. Unassigned slots are empty.
    pub fn shortcut_labels(&self) -> [String; 3] {
        self.target.ivars().shortcuts.borrow().labels()
    }

    pub fn set_notice(&self, notice: Option<&str>) {
        let Some(button) = self.item.button(self.target.mtm()) else {
            return;
        };
        let has_icon = button.image().is_some();
        self.item.setLength(if notice.is_some() {
            NSVariableStatusItemLength
        } else {
            NSSquareStatusItemLength
        });
        if has_icon {
            button.setImagePosition(if notice.is_some() {
                NSCellImagePosition::ImageLeft
            } else {
                NSCellImagePosition::ImageOnly
            });
        }
        button.setTitle(&NSString::from_str(notice.unwrap_or(if has_icon {
            ""
        } else {
            "W"
        })));
    }

    pub fn displayed_notice(&self) -> Option<String> {
        let button = self.item.button(self.target.mtm())?;
        let title = button.title().to_string();
        (!title.is_empty() && title != "W").then_some(title)
    }

    pub fn set_recording_state(&self, paused: bool, save_failed: bool) {
        self.target.ivars().paused.set(paused);
        self.target.ivars().save_failed.set(save_failed);
        self.update_recording_appearance();
    }

    pub fn set_recording(&self, enabled: bool) {
        self.target.ivars().recording.set(enabled);
        self.update_recording_appearance();
    }

    fn update_recording_appearance(&self) {
        let state = self.target.ivars();
        if let Some(button) = self.item.button(self.target.mtm()) {
            button.setAppearsDisabled(
                !state.recording.get() || state.paused.get() || state.save_failed.get(),
            );
        }
    }
}

impl Drop for StatusItem {
    fn drop(&mut self) {
        self.target.ivars().shortcuts.borrow_mut().suspend();
        // SAFETY: This balances the observation registered during installation.
        unsafe {
            let _: () = msg_send![
                &self.item,
                removeObserver: &*self.target,
                forKeyPath: ns_string!("visible")
            ];
        }
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}
