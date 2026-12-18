//! Native checks with isolated preferences and in-process inputs.
use objc2::{MainThreadMarker, MainThreadOnly, msg_send, rc::autoreleasepool};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSEvent, NSMenu, NSPanel, NSScreen, NSStatusWindowLevel,
    NSWindowCollectionBehavior as Behavior, NSWindowStyleMask,
};
use objc2_foundation::{NSMouseInRect, NSSize, NSString};
use std::{cell::Cell, rc::Rc, time::Duration};
use wdrop_platform_macos::{
    PlatformCapabilities as Mac, StatusAction, StatusItem, StatusItemDropHost, WindowPlacement,
};

fn titles(menu: &NSMenu) -> Vec<String> {
    menu.itemArray()
        .iter()
        .map(|item| {
            if item.isSeparatorItem() {
                String::from("-")
            } else {
                item.title().to_string()
            }
        })
        .collect()
}

fn check_placement(mtm: MainThreadMarker) {
    let placement = WindowPlacement::under_pointer().unwrap();
    let screen = NSScreen::screens(mtm)
        .iter()
        .find(|s| NSMouseInRect(NSEvent::mouseLocation(), s.frame(), false))
        .unwrap();
    let frame = placement.sheet_frame(316.);
    assert_eq!(frame.origin, screen.frame().origin);
    assert_eq!(frame.size, NSSize::new(screen.frame().size.width, 316.));
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        frame,
        NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    Mac::configure_sheet_window(&panel);
    panel.setFrame_display(frame, false);
    assert_eq!(panel.frame(), frame);
    assert_eq!(panel.level(), NSStatusWindowLevel);
    assert!(panel.isFloatingPanel() && !panel.hidesOnDeactivate() && !panel.isMovable());
    assert!(
        panel
            .styleMask()
            .contains(NSWindowStyleMask::NonactivatingPanel)
    );
    assert!(!panel.isOpaque() && !panel.hasShadow());
    assert_eq!(
        panel.collectionBehavior(),
        Behavior::CanJoinAllSpaces | Behavior::FullScreenAuxiliary | Behavior::IgnoresCycle
    );
    println!(
        "PASS pointer display {:?} visible {:?}, Sheet {:?} level {}, Spaces and full-screen flags",
        screen.frame(),
        screen.visibleFrame(),
        frame,
        panel.level()
    );
}

fn check_login_item() {
    let bundle = objc2_foundation::NSBundle::mainBundle();
    let identifier = bundle
        .bundleIdentifier()
        .expect("run inside a fixture bundle");
    assert!(
        identifier
            .to_string()
            .starts_with("com.yepyeel.wdrop.test.login.")
    );
    let before = Mac::login_item_status();
    assert!(!before.is_registered(), "login fixture must start disabled");
    let registration = Mac::set_login_item_enabled(true);
    let registered = Mac::login_item_status();
    // Always attempt cleanup before asserting the observed registration result.
    let removal = Mac::set_login_item_enabled(false);
    let after = Mac::login_item_status();
    println!("Login item {before:?} -> {registered:?} -> {after:?}");
    removal.expect("unregister login fixture");
    assert_eq!(after, before);
    registration.expect("register login fixture");
    assert!(registered.is_registered());
    println!("PASS ServiceManagement registration and removal");
}

pub(super) fn main() {
    autoreleasepool(|_| {
        let mtm = MainThreadMarker::new().unwrap();
        let _app = NSApplication::sharedApplication(mtm);
        if std::env::args().nth(1).as_deref() == Some("--login-item") {
            return check_login_item();
        }
        Mac::isolate_smoke_preferences();
        check_placement(mtm);
        Mac::set_preference_bool("general.statusItemVisible", true);
        let received = Rc::new(Cell::new(None));
        let actions = received.clone();
        let status =
            StatusItem::install(false, true, move |action| actions.set(Some(action))).unwrap();
        let button = status.status_button().unwrap();
        assert!(status.status_window().is_some());
        let icon = button.image().expect("the development pocket icon");
        assert_eq!(icon.size(), NSSize::new(20., 20.));
        assert!(!icon.isTemplate());
        // SAFETY: NSStatusBarButton implements the NSAccessibility label getter.
        let label: objc2::rc::Retained<NSString> =
            unsafe { msg_send![&button, accessibilityLabel] };
        assert_eq!(label.to_string(), "wdrop-dev");
        status.highlight_drop(true);
        assert!(button.isHighlighted());
        status.highlight_drop(false);
        assert!(!button.isHighlighted());
        // SAFETY: StatusItem retains the target of this button during the click.
        unsafe { button.performClick(None) };
        assert_eq!(received.take(), Some(StatusAction::ToggleSheet));
        status.set_pause_duration(Some(Duration::from_secs(300)));
        status.set_recording_state(true, true);
        assert!(button.appearsDisabled());
        let menu = status.smoke_menu();
        let items = titles(&menu);
        assert_eq!(
            items[..6],
            [
                "Open Sheet",
                "Manager & Settings",
                "-",
                "Clipboard History",
                "Can't Save · Recording Paused",
                "Retry Saving"
            ]
        );
        assert!(items[6].starts_with("Paused until "));
        assert_eq!(items[7..], ["Resume Recording", "-", "Quit wdrop-dev"]);
        let failure = menu.itemWithTitle(&NSString::from_str(&items[4])).unwrap();
        assert!(!failure.isEnabled() && !failure.isSectionHeader());
        menu.performActionForItemAtIndex(5);
        assert_eq!(received.take(), Some(StatusAction::RetrySaving));
        status.set_recording_state(false, false);
        assert!(!button.appearsDisabled());
        assert_eq!(
            titles(&status.smoke_menu())[4..7],
            [
                "Pause for 5 Minutes",
                "Pause for 1 Hour",
                "Pause Until Resumed"
            ]
        );
        println!("PASS status button, icon, pause, save failure, retry and resume menu");
        static AVAILABLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        use std::sync::atomic::Ordering;
        status.set_update_handler(
            || AVAILABLE.load(Ordering::Relaxed),
            || AVAILABLE.swap(false, Ordering::Relaxed),
        );
        assert_eq!(titles(&status.smoke_menu())[7..], ["-", "Quit wdrop-dev"]);
        AVAILABLE.store(true, Ordering::Relaxed);
        let menu = status.smoke_menu();
        let update = menu.itemAtIndex(8).unwrap();
        assert_eq!(
            update.attributedTitle().unwrap().string().to_string(),
            "Install Update●"
        );
        menu.performActionForItemAtIndex(8);
        assert_eq!(titles(&status.smoke_menu())[7..], ["-", "Quit wdrop-dev"]);
        println!("PASS update hook, availability, badged item and action");
        status.set_classification_handler(|| Some("Working"));
        status.set_agent_status(Some("2 Connected"));
        let menu = status.smoke_menu();
        assert_eq!(
            titles(&menu)[7..],
            [
                "-",
                "Smart Categories",
                "Working",
                "-",
                "Agent Access",
                "2 Connected",
                "Turn Off Agent Access",
                "-",
                "Quit wdrop-dev"
            ]
        );
        assert!(!menu.itemAtIndex(9).unwrap().isEnabled());
        assert!(!menu.itemAtIndex(12).unwrap().isEnabled());
        menu.performActionForItemAtIndex(13);
        assert_eq!(received.take(), Some(StatusAction::DisableAgentAccess));
        status.set_agent_status(None);
        status.set_classification_handler(|| None);
        assert_eq!(titles(&status.smoke_menu())[7..], ["-", "Quit wdrop-dev"]);
        println!("PASS live service sections, disabled status rows and Turn Off Agent Access");
        let shelf = gpui::Keystroke::parse("ctrl-alt-shift-cmd-k").unwrap();
        let library = gpui::Keystroke::parse("ctrl-alt-shift-cmd-l").unwrap();
        status.set_shortcut(1, Some(&shelf)).unwrap();
        assert!(status.set_shortcut(2, Some(&shelf)).is_err());
        status.set_shortcut(2, Some(&library)).unwrap();
        assert_eq!(status.shortcut_labels(), ["⌃⇧⌘V", "⌃⌥⇧⌘K", "⌃⌥⇧⌘L"]);
        assert_eq!(
            status
                .smoke_menu()
                .itemAtIndex(0)
                .unwrap()
                .keyEquivalent()
                .to_string(),
            "v"
        );
        drop(status);
        let readonly = StatusItem::install(true, false, |_| {}).unwrap();
        assert_eq!(readonly.shortcut_labels(), ["⌃⇧⌘V", "⌃⌥⇧⌘K", "⌃⌥⇧⌘L"]);
        println!("PASS native registration, duplicate rejection and restoration after recreation");
        readonly.set_agent_status(Some("已连接 1 个"));
        readonly.set_classification_handler(|| Some("正常"));
        assert_eq!(
            titles(&readonly.smoke_menu()),
            [
                "打开底部栏",
                "管理与设置",
                "-",
                "剪贴板记录",
                "只读",
                "-",
                "退出 wdrop-dev"
            ]
        );
        drop(readonly);
        println!("PASS Chinese read-only status menu and drop highlighting");
        Mac::clear_smoke_preferences();
    });
}
