use std::{
    cell::Cell,
    rc::{Rc, Weak},
    time::Duration,
};

use global_hotkey::{
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
    hotkey::{Code, HotKey, Modifiers},
};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained, sel,
};
use objc2_app_kit::{
    NSApplication, NSCellImagePosition, NSEventMask, NSEventModifierFlags, NSEventType, NSImage,
    NSMenu, NSMenuItem, NSSquareStatusItemLength, NSStatusBar, NSStatusBarButton, NSStatusItem,
    NSStatusItemBehavior, NSVariableStatusItemLength,
};
use objc2_foundation::{NSData, NSObject, NSPoint, NSSize, NSString, ns_string};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusAction {
    ToggleSheet,
    OpenSheet,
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
    chinese: bool,
    hotkey: Option<GlobalHotKeyManager>,
}

// Carbon dispatches keyboard shortcuts on the application's main event loop.
// The global-hotkey handler can only be installed once, while the UI may be recreated.
thread_local! {
    static CURRENT: Cell<Weak<StatusState>> = const { Cell::new(Weak::new()) };
}

fn shortcut() -> HotKey {
    HotKey::new(
        Some(Modifiers::SUPER | Modifiers::CONTROL | Modifiers::SHIFT),
        Code::KeyV,
    )
}

fn install_shortcut() -> Result<GlobalHotKeyManager, global_hotkey::Error> {
    let manager = GlobalHotKeyManager::new()?;
    GlobalHotKeyEvent::set_event_handler(Some(|event: GlobalHotKeyEvent| {
        if event.state() != HotKeyState::Pressed || event.id() != shortcut().id() {
            return;
        }
        CURRENT.with(|slot| {
            let weak = slot.take();
            let current = weak.upgrade();
            slot.set(weak);
            if let Some(state) = current {
                (state.callback)(StatusAction::ToggleSheet);
            }
        });
    }));
    manager.register(shortcut())?;
    Ok(manager)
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
            let suspended = state.hotkey.as_ref().filter(|manager| manager.unregister(shortcut()).is_ok());
            menu.popUpMenuPositioningItem_atLocation_inView(None, NSPoint::ZERO, Some(sender));
            if let Some(manager) = suspended {
                if let Err(error) = manager.register(shortcut()) {
                    eprintln!("Could not restore Sheet shortcut: {error}");
                }
            }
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
                9 => StatusAction::RetrySaving,
                _ => return,
            };
            (self.ivars().callback)(action);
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
        let open = add(
            1,
            "Open Sheet",
            "打开底部栏",
            if state.hotkey.is_some() { "v" } else { "" },
        );
        open.setKeyEquivalentModifierMask(
            NSEventModifierFlags::Command
                | NSEventModifierFlags::Shift
                | NSEventModifierFlags::Control,
        );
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
        if !state.can_record && !state.save_failed.get() {
            menu.addItem(&NSMenuItem::sectionHeaderWithTitle(
                &text("Read Only", "只读"),
                mtm,
            ));
        } else if state.paused.get() {
            add(5, "Resume Recording", "恢复记录", "");
        } else if state.can_record {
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
        let hotkey = install_shortcut()
            .map_err(|e| eprintln!("Could not register ⌃⇧⌘V: {e}"))
            .ok();
        let state = Rc::new(StatusState {
            callback: Box::new(callback),
            paused: Cell::new(false),
            save_failed: Cell::new(false),
            can_record,
            chinese,
            hotkey,
        });
        CURRENT.set(Rc::downgrade(&state));
        let target = StatusTarget::alloc(mtm).set_ivars(state);
        // SAFETY: The superclass is NSObject and the ivars have already been set.
        let target: Retained<StatusTarget> = unsafe { msg_send![super(target), init] };
        item.setBehavior(NSStatusItemBehavior::RemovalAllowed);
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
        Ok(Self { item, target })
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
        if let Some(button) = self.item.button(self.target.mtm()) {
            button.setAppearsDisabled(paused || save_failed);
        }
    }
}

impl Drop for StatusItem {
    fn drop(&mut self) {
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
        if let Some(manager) = &self.target.ivars().hotkey {
            let _ = manager.unregister(shortcut());
        }
    }
}
