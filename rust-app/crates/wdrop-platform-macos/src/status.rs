mod drop_mode;
pub use drop_mode::PromiseDelivery;
mod shortcuts;

use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    rc::{Rc, Weak},
    time::Duration,
};

use global_hotkey::GlobalHotKeyEvent;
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
pub use shortcuts::ShortcutRuntime;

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
    DisableAgentAccess,
    Quit,
}

#[derive(Clone, Copy)]
struct UpdateHandler {
    available: fn() -> bool,
    check: fn() -> bool,
}

type ClassificationHandler = Box<dyn Fn() -> Option<&'static str>>;

struct StatusState {
    undo_cut: RefCell<Option<Box<dyn FnOnce()>>>,
    cancel_import: RefCell<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>>,
    updates: Cell<Option<UpdateHandler>>,
    classification: RefCell<Option<ClassificationHandler>>,
    agent: RefCell<Option<String>>,
    callback: Box<dyn Fn(StatusAction)>,
    paused: Cell<bool>,
    resume_at: Cell<Option<f64>>,
    save_failed: Cell<bool>,
    can_record: bool,
    recording: Cell<bool>,
    chinese: bool,
    shortcuts: RefCell<ShortcutRuntime>,
}

// Carbon dispatches keyboard shortcuts on the application's main event loop.
// The global-hotkey handler can only be installed once, while the UI may be recreated.
thread_local! {
    static CURRENT: RefCell<Weak<StatusState>> = const { RefCell::new(Weak::new()) };
}

fn handle_shortcut(event: GlobalHotKeyEvent) {
    if let Some(state) = CURRENT.with_borrow(Weak::upgrade) {
        let action = state
            .shortcuts
            .borrow_mut()
            .action(event.id(), event.state());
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
                12 => {
                    if let Some(undo) = self.ivars().undo_cut.take() { undo(); }
                    return;
                }
                11 => {
                    if let Some(cancel) = self.ivars().cancel_import.borrow().as_ref() {
                        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    return;
                }
                1 => StatusAction::OpenSheet,
                2 => StatusAction::Pause(Some(Duration::from_secs(300))),
                3 => StatusAction::Pause(Some(Duration::from_secs(3600))),
                4 => StatusAction::Pause(None),
                5 => StatusAction::Resume,
                6 => StatusAction::Quit,
                7 => StatusAction::OpenManagement,
                8 => {
                    if let Some(handler) = self.ivars().updates.get() && (handler.available)() {
                        (handler.check)();
                    }
                    return;
                }
                9 => StatusAction::RetrySaving,
                10 if self.ivars().can_record && self.ivars().agent.borrow().is_some() => StatusAction::DisableAgentAccess,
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
        let info = |title: &NSString| {
            let item = NSMenuItem::new(mtm);
            item.setTitle(title);
            item.setEnabled(false);
            menu.addItem(&item);
            item
        };
        let open = add(1, "Open Sheet", "打开底部栏", "");
        state.shortcuts.borrow().apply_sheet_to_menu(&open);
        if state.cancel_import.borrow().is_some() {
            add(11, "Cancel Import", "取消导入", "");
        }
        if state.undo_cut.borrow().is_some() {
            add(12, "Undo Move", "撤销剪切", "");
        }
        add(7, "Manager & Settings", "管理与设置", "");

        menu.addItem(&NSMenuItem::separatorItem(mtm));
        menu.addItem(&NSMenuItem::sectionHeaderWithTitle(
            &text("Clipboard History", "剪贴板记录"),
            mtm,
        ));
        if state.save_failed.get() {
            let failure = info(&text(
                "Can't Save · Recording Paused",
                "暂时无法保存 · 已暂停记录",
            ));
            failure.setToolTip(Some(&text(
                "Pending items are kept. Free up disk space or reconnect the storage, then retry.",
                "待保存的内容已保留。请腾出磁盘空间或重新连接存储设备，然后重试。",
            )));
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
            if let Some(at) = state.resume_at.get() {
                use objc2_foundation::{NSDate, NSDateFormatter, NSDateFormatterStyle};
                let time = NSDateFormatter::localizedStringFromDate_dateStyle_timeStyle(
                    &NSDate::dateWithTimeIntervalSince1970(at),
                    NSDateFormatterStyle::NoStyle,
                    NSDateFormatterStyle::ShortStyle,
                );
                let title = if state.chinese {
                    format!("已暂停，{time} 恢复")
                } else {
                    format!("Paused until {time}")
                };
                info(&NSString::from_str(&title));
            }
            add(5, "Resume Recording", "恢复记录", "");
        } else {
            add(2, "Pause for 5 Minutes", "暂停 5 分钟", "");
            add(3, "Pause for 1 Hour", "暂停 1 小时", "");
            add(4, "Pause Until Resumed", "暂停，直到手动恢复", "");
        }
        if let Some(label) = state
            .classification
            .borrow()
            .as_ref()
            .and_then(|status| status())
        {
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            menu.addItem(&NSMenuItem::sectionHeaderWithTitle(
                &text("Smart Categories", "智能分类"),
                mtm,
            ));
            info(&NSString::from_str(label));
        }
        if let Some(label) = state.agent.borrow().as_deref() {
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            menu.addItem(&NSMenuItem::sectionHeaderWithTitle(
                &text("Agent Access", "Agent 接入"),
                mtm,
            ));
            info(&NSString::from_str(label));
            add(10, "Turn Off Agent Access", "关闭 Agent 接入", "");
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        if state
            .updates
            .get()
            .is_some_and(|handler| (handler.available)())
        {
            let install = add(8, "Install Update", "更新版本", "");
            badge_update(&install);
        }
        add(6, "Quit wdrop-dev", "退出 wdrop-dev", "q");
        menu
    }
}

fn badge_update(item: &NSMenuItem) {
    use objc2_app_kit::{
        NSBaselineOffsetAttributeName, NSColor, NSFont, NSFontAttributeName,
        NSForegroundColorAttributeName,
    };
    use objc2_foundation::{NSMutableAttributedString, NSNumber, NSRange};

    let title = item.title();
    let label =
        NSMutableAttributedString::initWithString(NSMutableAttributedString::alloc(), &title);
    let dot = NSMutableAttributedString::initWithString(
        NSMutableAttributedString::alloc(),
        ns_string!("●"),
    );
    let badge = NSRange::new(0, dot.length());
    // SAFETY: The ranges cover each string in UTF-16, using AppKit's attribute value types.
    unsafe {
        label.addAttribute_value_range(
            NSFontAttributeName,
            &NSFont::menuFontOfSize(0.),
            NSRange::new(0, label.length()),
        );
        dot.addAttribute_value_range(NSFontAttributeName, &NSFont::systemFontOfSize(7.), badge);
        dot.addAttribute_value_range(
            NSForegroundColorAttributeName,
            &NSColor::systemRedColor(),
            badge,
        );
        dot.addAttribute_value_range(NSBaselineOffsetAttributeName, &NSNumber::new_i32(6), badge);
        let _: () = msg_send![item, setAccessibilityLabel: &*title];
    }
    label.appendAttributedString(&dot);
    item.setAttributedTitle(Some(&label));
}

pub struct StatusItem {
    destination: Option<Retained<drop_mode::NativeDestination>>,
    item: Retained<NSStatusItem>,
    target: Retained<StatusTarget>,
}

/// Native drag destination for the status icon. The caller retains its window delegate.
pub trait StatusItemDropHost {
    fn status_button(&self) -> Option<Retained<NSStatusBarButton>>;
    fn status_window(&self) -> Option<Retained<objc2_app_kit::NSWindow>> {
        self.status_button()?.window()
    }
    fn highlight_drop(&self, highlight: bool) {
        if let Some(button) = self.status_button() {
            button.highlight(highlight);
        }
    }
}
impl StatusItemDropHost for StatusItem {
    fn status_button(&self) -> Option<Retained<NSStatusBarButton>> {
        self.item.button(self.target.mtm())
    }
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
            cancel_import: RefCell::default(),
            undo_cut: RefCell::default(),
            callback: Box::new(callback),
            updates: Cell::new(None),
            classification: RefCell::default(),
            agent: RefCell::default(),
            paused: Cell::new(false),
            resume_at: Cell::new(None),
            save_failed: Cell::new(false),
            can_record,
            recording: Cell::new(true),
            chinese,
            shortcuts: RefCell::new(ShortcutRuntime::load(mtm)),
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
        // SAFETY: NSStatusBarButton implements NSAccessibility.
        unsafe {
            let _: () = msg_send![&button, setAccessibilityLabel: ns_string!("wdrop-dev")];
        }
        button.setToolTip(Some(ns_string!("wdrop-dev")));
        // SAFETY: The target implements statusClicked: and is retained until Drop.
        unsafe {
            button.setTarget(Some(&target));
            button.setAction(Some(sel!(statusClicked:)));
        }
        button.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
        PlatformCapabilities::set_preference_bool(STATUS_ITEM_VISIBLE, item.isVisible());
        Ok(Self {
            item,
            target,
            destination: None,
        })
    }

    #[cfg(feature = "native-smoke")]
    pub fn smoke_menu(&self) -> Retained<NSMenu> {
        self.target.menu()
    }

    /// Supply the localized queue status, or `None` when classification is off.
    pub fn set_classification_handler(&self, status: impl Fn() -> Option<&'static str> + 'static) {
        let state = self.target.ivars();
        if state.can_record {
            state.classification.replace(Some(Box::new(status)));
        }
    }

    /// Supply the localized helper status, or `None` when Agent Access is off.
    pub fn set_agent_status(&self, label: Option<&str>) {
        let state = self.target.ivars();
        if state.can_record {
            state.agent.replace(label.map(str::to_owned));
        }
    }

    /// The updater owns availability and the confirmation flow. Query it on each menu opening.
    pub fn set_update_handler(&self, available: fn() -> bool, check: fn() -> bool) {
        self.target
            .ivars()
            .updates
            .set(Some(UpdateHandler { available, check }));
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

    pub fn offer_cut_undo(&self, undo: impl FnOnce() + 'static) {
        self.target.ivars().undo_cut.replace(Some(Box::new(undo)));
    }

    pub fn set_import_cancel(&self, cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>) {
        self.target.ivars().cancel_import.replace(cancel);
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

    pub fn set_pause_duration(&self, duration: Option<Duration>) {
        self.target.ivars().resume_at.set(duration.map(|delay| {
            objc2_foundation::NSDate::date().timeIntervalSince1970() + delay.as_secs_f64()
        }));
    }

    pub fn set_recording_state(&self, paused: bool, save_failed: bool) {
        if !paused {
            self.target.ivars().resume_at.set(None);
        }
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
            button.setAppearsDisabled(state.paused.get() || state.save_failed.get());
        }
    }
}

impl Drop for StatusItem {
    fn drop(&mut self) {
        self.remove_imports();
        self.target.ivars().shortcuts.borrow_mut().disconnect();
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
