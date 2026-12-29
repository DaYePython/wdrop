//! Runs inside a throwaway, signed app bundle served by the local fixture.
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::{MainThreadMarker, Message, msg_send, rc::Retained};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSButton, NSModalPanelRunLoopMode, NSTextField,
    NSView,
};
use objc2_foundation::{
    NSBundle, NSDefaultRunLoopMode, NSRunLoop, NSString, NSTimer, NSUserDefaults,
};
use std::{env, fs, path::PathBuf, process};
use wdrop_platform_macos::{PlatformCapabilities as Mac, StatusItem};

thread_local! {
    static STATUS: StatusItem = StatusItem::install(false, true, |_| {}).unwrap();
}

fn root() -> PathBuf {
    let bundle = NSBundle::mainBundle().bundlePath().to_string();
    PathBuf::from(bundle).parent().unwrap().to_owned()
}

fn finish(ok: bool) -> ! {
    Mac::clear_smoke_preferences();
    let defaults = NSUserDefaults::standardUserDefaults();
    defaults.removePersistentDomainForName(&NSBundle::mainBundle().bundleIdentifier().unwrap());
    for key in [
        "SUSkippedVersion",
        "SUSkippedMajorVersion",
        "SUSkippedMajorSubreleaseVersion",
    ] {
        defaults.removeObjectForKey(&NSString::from_str(key));
    }
    defaults.synchronize();
    process::exit(if ok { 0 } else { 1 });
}

fn button(view: &NSView, id: &str) -> Option<Retained<NSButton>> {
    if view.isHidden() {
        return None;
    }
    if let Some(button) = view.downcast_ref::<NSButton>() {
        let name: Option<Retained<NSString>> =
            unsafe { msg_send![button, accessibilityIdentifier] };
        let matches =
            name.is_some_and(|name| name.to_string() == id) || button.title().to_string() == id;
        if matches && button.isEnabled() {
            return Some(button.retain());
        }
    }
    view.subviews().iter().find_map(|child| button(&child, id))
}

fn labels(view: &NSView) -> String {
    if let Some(label) = view.downcast_ref::<NSTextField>() {
        return label.stringValue().to_string();
    }
    view.subviews()
        .iter()
        .map(|child| labels(&child))
        .collect::<Vec<_>>()
        .join(" ")
}

fn step(case: String, stage: u8) {
    let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    if let Some(window) = app.modalWindow() {
        let message = labels(&window.contentView().unwrap());
        eprintln!("Sparkle alert: {message}");
        if case == "deny" && message.contains("prepare the update") {
            assert_eq!(stage, 2);
            app.stopModal();
            schedule(case, 3);
            return;
        }
        finish(case == "tamper" && stage == 1 && message.contains("improperly signed"));
    }
    if case == "deny" && stage == 3 && Mac::updates().can_check() && root().join("resumed").exists()
    {
        finish(Mac::update_available());
    }
    if case == "scheduled" && stage == 0 {
        // Scheduled checks should offer the update only in the menu until chosen.
        for window in app.windows().iter().filter(|w| w.isVisible()) {
            if let Some(view) = window.contentView() {
                assert!(button(&view, "Install Update").is_none());
            }
        }
        if Mac::update_available() && Mac::updates().can_check() {
            let menu = STATUS.with(StatusItem::smoke_menu);
            let index = (0..menu.numberOfItems())
                .find(|&i| {
                    menu.itemAtIndex(i)
                        .and_then(|item| item.attributedTitle())
                        .is_some_and(|title| title.string().to_string() == "Install Update●")
                })
                .expect("scheduled update missing from status menu");
            menu.performActionForItemAtIndex(index);
            schedule(case, 1);
        } else {
            schedule(case, 0);
        }
        return;
    }
    let id = match (stage, case.as_str()) {
        (0, "later") => "Remind Me Later",
        (0, _) => "Install Update",
        (1, "scheduled" | "later") if Mac::update_available() => "Skip This Version",
        (1, "cancel") if root().join("downloading").exists() => "SUStatusCancel",
        (1, "cancel") => "",
        (1, _) => "SUStatusInstallAndRelaunch",
        _ => "",
    };
    if stage == 2
        && matches!(case.as_str(), "scheduled" | "later" | "cancel")
        && Mac::updates().can_check()
    {
        finish(
            !root().join("prepared").exists()
                && (case == "cancel" || !Mac::update_available()),
        );
    }
    if !id.is_empty() {
        for window in app.windows().iter().filter(|w| w.isVisible()) {
            let Some(view) = window.contentView() else {
                continue;
            };
            if let Some(button) = button(&view, id) {
                eprintln!("Clicking {id}");
                if case == "tamper" && stage > 0 {
                    finish(false);
                }
                schedule(case, stage + 1);
                unsafe { button.performClick(None) };
                return;
            }
        }
    }
    if stage == 1 && case == "later" && Mac::update_available() && Mac::updates().can_check() {
        assert!(Mac::check_for_updates());
    }
    schedule(case, stage);
}

fn schedule(case: String, stage: u8) {
    // Sparkle presents signing errors in an AppKit modal loop. Main-queue work
    // can be blocked until the alert closes, so observe both run-loop modes.
    let callback = RcBlock::new(move |_| step(case.clone(), stage));
    unsafe {
        let timer = NSTimer::timerWithTimeInterval_repeats_block(0.1, false, &callback);
        let main = NSRunLoop::mainRunLoop();
        main.addTimer_forMode(&timer, NSDefaultRunLoopMode);
        main.addTimer_forMode(&timer, NSModalPanelRunLoopMode);
    }
}

fn main() {
    let bundle = NSBundle::mainBundle();
    let identifier = bundle.bundleIdentifier().unwrap().to_string();
    assert!(identifier.starts_with("com.yepyeel.wdrop.test."));
    let build = bundle
        .objectForInfoDictionaryKey(&NSString::from_str("CFBundleVersion"))
        .unwrap();
    if build.downcast::<NSString>().unwrap().to_string() == "2" {
        fs::write(root().join("restarted"), "2").unwrap();
        finish(true);
    }
    let case = env::var("WDROP_FIXTURE_CASE").unwrap();
    if case == "install" {
        // Hold the same shared lease as a live import, until the test releases it.
        let operation = wdrop_persistence::FileOperationGuard::acquire(&root()).unwrap();
        std::thread::spawn(move || {
            std::io::stdin().read_line(&mut String::new()).unwrap();
            drop(operation);
        });
    }
    let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    DispatchQueue::main().exec_async(move || {
        let deny = case == "deny";
        Mac::set_update_agent_handler(
            move || {
                fs::write(root().join("prepared"), "ok").map_err(|e| e.to_string())?;
                if deny {
                    Err("fixture refused suspension".into())
                } else {
                    Ok(())
                }
            },
            || {
                fs::write(root().join("resumed"), "ok").unwrap();
            },
        );
        let database = root().join("wdrop.sqlite");
        assert!(Mac::start_updates(&database, false, None).is_none());
        let read_only = Mac::updates();
        assert!(read_only.has_feed() && !read_only.started());
        assert!(!Mac::check_for_updates() && read_only.set_automatic(true).is_err());
        if case == "scheduled" {
            Mac::isolate_smoke_preferences();
            STATUS
                .with(|item| Mac::start_updates(&database, true, Some(item)))
                .unwrap();
            schedule(case, 0);
            return;
        }
        let changes = Mac::start_updates(&database, true, None).unwrap();
        let updates = Mac::updates();
        updates.set_automatic(false).unwrap();
        assert!(!updates.automatic() && changes.try_recv().is_ok());
        updates.set_automatic(true).unwrap();
        assert!(updates.automatic());
        assert!(Mac::check_for_updates());
        schedule(case, 0);
    });
    app.run();
}
