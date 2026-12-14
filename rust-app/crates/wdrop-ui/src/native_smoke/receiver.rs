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
    let fixture = std::rc::Rc::new(wdrop_platform_macos::PasteFixture {
        target: pid,
        trusted: true.into(),
        secure: false.into(),
        deliver: Box::new(move || command(&destination, "paste")),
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
        "Return delivers to the named receiver",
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
}
