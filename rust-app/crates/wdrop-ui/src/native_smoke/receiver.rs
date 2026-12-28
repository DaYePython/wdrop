use super::*;
use std::fs;
use std::path::Path;

pub(super) fn command(receiver: &Path, name: &str) {
    let tmp = receiver.join("pending");
    fs::write(&tmp, name).unwrap();
    fs::rename(tmp, receiver.join("command")).unwrap();
}

pub(super) async fn test(
    handle: WindowHandle<SheetWindow>,
    panel: &NSWindow,
    root: PathBuf,
    cx: &mut AsyncApp,
) {
    let target = root.join("target");
    let ready = fs::read_to_string(target.join("ready")).unwrap();
    let (pid, name) = ready.split_once('\n').unwrap();
    let pid = pid.parse::<i32>().unwrap();
    check(
        frontmost() == Some(pid),
        "controlled receiver is the original foreground app",
    );
    let board = NSPasteboard::pasteboardWithName(&NSString::from_str(name));
    let destination = target.clone();
    let native = std::env::var_os("WDROP_PASTE_NATIVE").is_some();
    if native {
        let executable =
            objc2_app_kit::NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
                .and_then(|app| app.executableURL())
                .and_then(|url| url.to_file_path())
                .and_then(|path| path.canonicalize().ok());
        check(
            executable == Some(root.join("Receiver").canonicalize().unwrap()),
            "verified disposable paste receiver",
        );
        check(
            Platform::accessibility_is_trusted(),
            "Accessibility for targeted key events",
        );
    }
    let fixture = std::rc::Rc::new(wdrop_platform::PasteFixture {
        target: pid,
        trusted: true.into(),
        secure: false.into(),
        deliver: if native {
            None
        } else {
            Some(Box::new(move || command(&destination, "paste")))
        },
    });
    let original = handle
        .update(cx, |sheet, _, _| {
            sheet.paste_fixture = Some(fixture.clone());
            sheet.pasteboard.replace(board.clone())
        })
        .unwrap();
    key(panel, "\r", 36, false);
    let result = target.join("result");
    check(
        wait_until(&handle, cx, |s| !s.shown && result.exists()).await,
        if native {
            "Return posts Command-V to the AppKit receiver"
        } else {
            "Return delivers to the named receiver"
        },
    );
    let payload = "Review is Friday at 3 PM.\nBring the second draft and the notes from last time.";
    let expected = format!(
        "1\nleft{payload}right\n{}",
        4 + payload.encode_utf16().count()
    );
    check(
        fs::read_to_string(&result).unwrap() == expected,
        "receiver inserted the fixture at the original range and restored the caret",
    );
    fs::remove_file(&result).unwrap();
    fixture.secure.set(true);
    command(&target, "reset");
    check(
        wait_until(&handle, cx, |_| target.join("reset").exists()).await,
        "reset receiver",
    );
    let title = handle
        .read_with(cx, |s, _| s.t("Paste into a password field?"))
        .unwrap();
    let confirmation = || {
        NSApplication::sharedApplication(MainThreadMarker::new().unwrap())
            .windows()
            .iter()
            .find(|w| w.isVisible() && w.title().to_string() == title)
    };
    for choice in ["cancel", "revoked", "copy", "reopen", "switch", "confirmed"] {
        handle
            .update(cx, |sheet, window, cx| {
                sheet.show(Zone::Clipboard, window, cx)
            })
            .unwrap();
        check(
            wait_until(&handle, cx, |s| !s.loading && panel.isKeyWindow()).await,
            "reopen controlled Sheet",
        );
        fixture.trusted.set(true);
        key(panel, "\r", 36, false);
        check(
            wait_until(&handle, cx, |s| !s.shown && confirmation().is_some()).await,
            "secure input requests confirmation",
        );
        check(!result.exists(), "secure input waits for consent");
        match choice {
            "revoked" => fixture.trusted.set(false),
            "copy" => publish(&board, &[&[("public.utf8-plain-text", b"new copy")]]),
            "reopen" => {
                handle
                    .update(cx, |s, w, cx| s.show(Zone::Clipboard, w, cx))
                    .unwrap();
            }
            "switch" => {
                command(&root.join("other"), "activate");
                check(
                    wait_until(&handle, cx, |_| frontmost() != Some(pid)).await,
                    "switched receiver",
                );
            }
            _ => {}
        }
        if choice != "reopen"
            && let Some(prompt) = confirmation()
        {
            let label = handle
                .read_with(cx, |s, _| {
                    s.t(if choice == "cancel" {
                        "Cancel"
                    } else {
                        "Paste"
                    })
                })
                .unwrap();
            check(press_button(&prompt.contentView().unwrap(), label), label);
        }
        check(
            wait_until(&handle, cx, |_| confirmation().is_none()).await,
            "dismiss confirmation",
        );
        Timer::after(Duration::from_millis(220)).await;
        if choice == "confirmed" {
            check(
                fs::read_to_string(&result).ok() == Some(expected.replacen("1\n", "2\n", 1)),
                "confirmed paste delivered once at original range",
            );
        } else {
            check(!result.exists(), choice);
        }
        if choice == "switch" {
            command(&target, "activate");
            check(
                wait_until(&handle, cx, |_| frontmost() == Some(pid)).await,
                "restore controlled receiver",
            );
        }
    }
    handle
        .update(cx, |sheet, window, cx| {
            sheet.paste_fixture = None;
            sheet.pasteboard = original;
            sheet.show(Zone::Clipboard, window, cx);
        })
        .unwrap();
    check(
        wait_until(&handle, cx, |s| !s.loading && panel.isKeyWindow()).await,
        "reopen after controlled delivery",
    );
    if std::env::var("WDROP_TEST_DRAG_OUT").as_deref() == Ok("1") {
        drag_out(handle, panel, &target, cx).await;
    }
}

async fn drag_out(
    handle: WindowHandle<SheetWindow>,
    panel: &NSWindow,
    target: &Path,
    cx: &mut AsyncApp,
) {
    use wdrop_domain::PreferenceKey as Pref;
    const PAYLOAD: &str = "Shelf drag fixture";
    let database = handle.read_with(cx, |s, _| s.database.clone()).unwrap();
    let writer = wdrop_persistence::DatabaseWriter::open(&database).unwrap();
    let (row, id) = writer
        .add_content(
            &[Representation::plain_text(PAYLOAD)],
            Zone::Shelf,
            None,
            None,
            None,
        )
        .unwrap();
    let reader = DatabaseReader::open(&database).unwrap();
    let writable = handle
        .update(cx, |s, _, cx| {
            s.choose(Choice::View(Scope::Shelf), cx);
            std::mem::replace(&mut s.writable, true)
        })
        .unwrap();
    let delivered = target.join("drop");
    let ended = target.join("drag-end");
    for mode in ["cancel", "keep", "remove"] {
        let remove = mode == "remove";
        Platform::set_preference_bool(Pref::SHEET_HIDES_AFTER_DRAG, mode != "keep");
        Platform::set_preference_bool(Pref::SHELF_REMOVES_DRAGGED_ITEMS, mode != "keep");
        check(
            wait_until(&handle, cx, |s| {
                !s.loading
                    && s.shown
                    && s.items().first().is_some_and(|i| i.id == Some(id))
                    && s.scroll.bounds_for_item(0).is_some()
            })
            .await,
            "Shelf card available for drag",
        );
        let point = handle
            .read_with(cx, |s, _| s.scroll.bounds_for_item(0).unwrap().center())
            .unwrap();
        let x = panel.frame().origin.x + f64::from(f32::from(point.x));
        let y = panel.frame().origin.y + panel.frame().size.height - f64::from(f32::from(point.y));
        command(
            target,
            &format!("drag {mode} {} {x} {y}", std::process::id()),
        );
        check(
            wait_until(&handle, cx, |s| s.drag.active).await,
            "AppKit accepted the card drag",
        );
        check(
            wait_until(&handle, cx, |s| {
                ended.exists()
                    && !s.drag.active
                    && !s.mutation_busy
                    && !s.motion.exiting()
                    && panel.isVisible() != remove
            })
            .await,
            "card drag ended",
        );
        check(
            fs::read_to_string(&ended).as_deref().ok() == Some("done"),
            "fixture windows visible during the drag",
        );
        fs::remove_file(&ended).unwrap();
        if mode == "cancel" {
            check(!delivered.exists(), "rejected drag did not deliver");
        } else {
            check(
                fs::read_to_string(&delivered).as_deref().ok() == Some(PAYLOAD),
                "external receiver read the card text",
            );
            fs::remove_file(&delivered).unwrap();
        }
        check(
            panel.isVisible() != remove && panel.alphaValue() == 1. && !panel.ignoresMouseEvents(),
            "drag-out visibility preference and panel restoration",
        );
        check(
            reader.recent_items("shelf", 1).unwrap().is_empty() == remove,
            "drag-out Shelf removal preference",
        );
    }
    handle
        .update(cx, |s, w, cx| s.show(Zone::Shelf, w, cx))
        .unwrap();
    check(
        wait_until(&handle, cx, |s| {
            !s.loading && panel.isKeyWindow() && s.undo.is_some()
        })
        .await,
        "Shelf drag receipt survives reopening",
    );
    key(panel, "z", 6, true);
    check(
        wait_until(&handle, cx, |s| {
            !s.mutation_busy && s.items().first().is_some_and(|i| i.id == Some(id))
        })
        .await,
        "Command-Z restores the dragged Shelf item",
    );
    writer.mark_deleted(&[row]).unwrap();
    handle
        .update(cx, |s, _, cx| {
            s.writable = writable;
            s.choose(Choice::View(Scope::Clipboard), cx);
        })
        .unwrap();
    check(
        wait_until(&handle, cx, |s| !s.loading && s.items().len() == 5).await,
        "return from drag fixture",
    );
}
