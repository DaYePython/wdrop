//! Native regression harness, only linked by the `native-smoke` example.
use super::*;
use gpui::{AsyncApp, Timer, WindowHandle};
use objc2::{
    AnyThread, Encode, Encoding, MainThreadMarker, msg_send, rc::Retained, runtime::ProtocolObject,
};
use objc2_app_kit::{
    NSApplication, NSBitmapImageFileType, NSBitmapImageRep, NSEvent, NSEventModifierFlags,
    NSEventType, NSWindow, NSWindowStyleMask, NSWorkspace,
};
use objc2_app_kit::{
    NSPasteboard, NSPasteboardItem, NSPasteboardWriting, NSTextInputClient, NSTextInputContext,
};
use objc2_foundation::{NSArray, NSData, NSNotFound};
use objc2_foundation::{NSDictionary, NSPoint, NSString};
use std::time::Duration;
use wdrop_persistence::{DatabaseReader, Representation};
use wdrop_platform_macos::{ClipboardMonitor, PasteOutcome, PasteRequest, StatusItem};

pub use crate::management::smoke::run as run_management;

// GPUI 0.2.2 registers its NSTextInputClient ranges as {NSRange=QQ}.
// Foundation's binding spells the same struct _NSRange. Keep objc2's ABI checks on.
#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
struct ClientRange(usize, usize);

// SAFETY: The two native-sized unsigned integers match GPUIView's registration.
unsafe impl Encode for ClientRange {
    const ENCODING: Encoding = Encoding::Struct("NSRange", &[usize::ENCODING, usize::ENCODING]);
}

fn frontmost() -> Option<i32> {
    NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|app| app.processIdentifier())
}

pub(crate) fn key(panel: &NSWindow, text: &str, code: u16, cmd: bool) {
    let flags = if cmd {
        NSEventModifierFlags::Command
    } else {
        NSEventModifierFlags::empty()
    };
    let chars = NSString::from_str(text);
    let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            kind, NSPoint::ZERO, flags, 0., panel.windowNumber(), None, &chars, &chars, false, code,
        ).unwrap();
        app.sendEvent(&event);
    }
}

#[allow(deprecated)]
pub(crate) fn capture(panel: &NSWindow, destination: PathBuf) {
    use objc2_core_graphics::{
        CGRectNull, CGWindowImageOption, CGWindowListCreateImage, CGWindowListOption,
    };
    // SAFETY: CGRectNull is an immutable CoreGraphics constant. Restrict the image to our NSPanel.
    let image = CGWindowListCreateImage(
        unsafe { CGRectNull },
        CGWindowListOption::OptionIncludingWindow,
        panel.windowNumber() as u32,
        CGWindowImageOption::BoundsIgnoreFraming,
    );
    let Some(image) = image else {
        fail("Panel screenshot unavailable");
    };
    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
    // SAFETY: An empty options dictionary uses the default PNG settings.
    let png = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
    .unwrap();
    std::fs::write(&destination, png.to_vec()).unwrap();
    println!("Saved {}", destination.display());
}

async fn wait_until(
    panel: &WindowHandle<SheetWindow>,
    cx: &mut AsyncApp,
    condition: impl Fn(&SheetWindow) -> bool,
) -> bool {
    for _ in 0..80 {
        Timer::after(Duration::from_millis(25)).await;
        if panel
            .read_with(cx, |sheet, _| condition(sheet))
            .unwrap_or(false)
        {
            return true;
        }
    }
    false
}

fn fail(message: &str) -> ! {
    // NSApplication terminates inside quit(), before checks after run() would execute.
    eprintln!("Native Sheet check failed: {message}");
    std::process::exit(1)
}

fn check(ok: bool, name: &str) {
    if !ok {
        fail(name);
    }
    println!("PASS {name}");
}

fn publish(board: &NSPasteboard, items: &[&[(&str, &[u8])]]) {
    let entries: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = items
        .iter()
        .map(|formats| {
            let item = NSPasteboardItem::new();
            for (name, data) in *formats {
                if !item.setData_forType(&NSData::with_bytes(data), &NSString::from_str(name)) {
                    fail("setting pasteboard data");
                }
            }
            ProtocolObject::from_retained(item)
        })
        .collect();
    board.clearContents();
    if !board.writeObjects(&NSArray::from_retained_slice(&entries)) {
        fail("publishing fixture");
    }
}

fn data(board: &NSPasteboard, index: usize, ty: &str) -> Option<Vec<u8>> {
    let items = board.pasteboardItems()?;
    if index >= items.len() {
        return None;
    }
    items
        .objectAtIndex(index)
        .dataForType(&NSString::from_str(ty))
        .map(|value| value.to_vec())
}

async fn test_clipboard(
    handle: WindowHandle<SheetWindow>,
    panel: &NSWindow,
    paths: &AppPaths,
    cx: &mut AsyncApp,
) {
    const TEXT: &str = "public.utf8-plain-text";
    const HTML: &str = "public.html";
    const SOURCE: &str = "org.nspasteboard.source";
    let board = handle
        .read_with(cx, |s, _| s.pasteboard.clone().unwrap())
        .unwrap();
    let pending = PasteRequest::prepare(Some(board.clone()));
    publish(&board, &[&[(TEXT, b"copied during loading")]]);
    check(
        pending
            .write(&[Representation::plain_text("stale selection")])
            .is_err()
            && data(&board, 0, TEXT).as_deref() == Some(b"copied during loading".as_slice()),
        "a new copy during loading wins over the older selection",
    );
    let monitor = ClipboardMonitor::on_pasteboard(board.clone()).unwrap();
    handle
        .update(cx, |sheet, _, cx| {
            sheet.writable = true;
            sheet.start_monitor(
                monitor,
                wdrop_domain::RegisteredPreferenceDefaults::default(),
                cx,
            );
            sheet.pause(None, cx);
        })
        .unwrap();
    let reader = DatabaseReader::open(&paths.database()).unwrap();
    publish(&board, &[&[(TEXT, b"while paused")]]);
    Timer::after(Duration::from_millis(650)).await;
    handle.update(cx, |sheet, _, cx| sheet.resume(cx)).unwrap();
    Timer::after(Duration::from_millis(650)).await;
    check(
        reader.recent_items("clipboard", 10).unwrap().len() == 5,
        "pause and resume skip intervening copies",
    );
    for (name, value) in [
        ("org.nspasteboard.ConcealedType", "1"),
        ("org.nspasteboard.TransientType", "1"),
        ("org.nspasteboard.AutoGeneratedType", "1"),
        (SOURCE, "com.apple.Passwords"),
    ] {
        publish(
            &board,
            &[&[(TEXT, b"excluded fixture"), (name, value.as_bytes())]],
        );
        let excluded = handle
            .update(cx, |sheet, _, _| {
                sheet.monitor.as_mut().unwrap().poll().is_none()
            })
            .unwrap();
        check(excluded, name);
    }
    let full = format!("Native round trip\n{}末尾", "中".repeat(1200));
    let html = b"<strong>Native round trip</strong>";
    let fixture: &[&[(&str, &[u8])]] = &[
        &[(HTML, html), (TEXT, full.as_bytes())],
        &[(TEXT, b"second item")],
    ];
    publish(&board, fixture);
    let visible = wait_until(&handle, cx, |s| {
        s.items().len() == 6 && s.items()[0].title == "Native round trip"
    })
    .await;
    if !visible {
        let stored = reader.recent_items("clipboard", 10).unwrap();
        let state = handle
            .update(cx, |sheet, _, _| {
                (
                    sheet
                        .items()
                        .iter()
                        .map(|item| item.title.clone())
                        .collect::<Vec<_>>(),
                    sheet.loading,
                    sheet.error.clone(),
                    sheet.paused,
                    sheet
                        .monitor
                        .as_mut()
                        .is_some_and(|monitor| monitor.poll().is_some()),
                )
            })
            .unwrap();
        eprintln!(
            "Clipboard smoke state: saved={}, visible={:?}, loading={}, error={:?}, paused={}, pending_snapshot={}",
            stored.len(),
            state.0,
            state.1,
            state.2,
            state.3,
            state.4
        );
    }
    check(visible, "monitor to SQLite to visible card");
    let row = reader.recent_items("clipboard", 10).unwrap().remove(0);
    let saved = reader.representations(row.row_id).unwrap();
    check(
        row.is_text_truncated
            && row.kind == "richText"
            && saved
                == [
                    Representation {
                        item_index: 0,
                        type_id: HTML.into(),
                        data: html.to_vec(),
                    },
                    Representation::plain_text(&full),
                    Representation {
                        item_index: 1,
                        type_id: TEXT.into(),
                        data: b"second item".to_vec(),
                    },
                ],
        "original types, order and full bytes",
    );
    let version = reader.data_version().unwrap();
    publish(&board, fixture);
    check(
        wait_until(&handle, cx, |_| reader.data_version().unwrap() != version).await
            && reader.recent_items("clipboard", 10).unwrap().len() == 6,
        "repeat capture deduplicates",
    );
    handle
        .update(cx, |sheet, _, cx| {
            sheet.selection.select(0);
            cx.notify();
        })
        .unwrap();
    board.clearContents();
    key(panel, "c", 8, true);
    check(
        wait_until(&handle, cx, |s| {
            s.shown && data(&board, 0, SOURCE).is_some()
        })
        .await
            && data(&board, 0, TEXT).as_deref() == Some(full.as_bytes())
            && data(&board, 0, HTML).as_deref() == Some(html.as_slice())
            && data(&board, 1, TEXT).as_deref() == Some(b"second item".as_slice()),
        "Command-C restores both pasteboard items without hiding",
    );
    check(
        handle
            .update(cx, |s, _, _| s.monitor.as_mut().unwrap().poll().is_none())
            .unwrap(),
        "own write ignored",
    );
    board.clearContents();
    key(panel, "\r", 36, false);
    check(
        wait_until(&handle, cx, |s| !s.shown).await
            && data(&board, 0, TEXT).as_deref() == Some(full.as_bytes()),
        "Return writes to private board and dismisses",
    );
    check(
        wait_until(&handle, cx, |s| {
            s.status
                .as_ref()
                .and_then(StatusItem::displayed_notice)
                .as_deref()
                == Some(s.t("Copied. Press ⌘V to paste."))
        })
        .await,
        "copy-only guidance appears in the menu bar after dismissal",
    );
    let written = PasteRequest::prepare(Some(board.clone()))
        .write(&[Representation::plain_text("prepared paste")])
        .unwrap();
    publish(&board, &[&[(TEXT, b"copied after dismissal")]]);
    check(
        written.finish() == PasteOutcome::Cancelled
            && data(&board, 0, TEXT).as_deref() == Some(b"copied after dismissal".as_slice()),
        "a new copy after dismissal cancels the pending paste",
    );
    board.clearContents();
    Timer::after(Duration::from_millis(2700)).await;
    check(
        handle
            .read_with(cx, |s, _| {
                s.status.as_ref().unwrap().displayed_notice().is_some()
            })
            .unwrap(),
        "guidance stays visible before timeout",
    );
    check(
        wait_until(&handle, cx, |s| {
            s.status.as_ref().unwrap().displayed_notice().is_none()
        })
        .await,
        "temporary menu bar guidance clears",
    );
    let source = paths.root.parent().unwrap().join("files");
    std::fs::create_dir_all(&source).unwrap();
    let files = [source.join("A 1.txt"), source.join("文档.txt")];
    for path in &files {
        std::fs::write(path, b"file fixture").unwrap();
    }
    let urls = files
        .each_ref()
        .map(|path| url::Url::from_file_path(path).unwrap());
    publish(
        &board,
        &[
            &[("public.file-url", urls[0].as_str().as_bytes())],
            &[("public.file-url", urls[1].as_str().as_bytes())],
        ],
    );
    check(
        wait_until(&handle, cx, |_| {
            reader.recent_items("clipboard", 10).unwrap().len() == 7
        })
        .await,
        "recording continues while hidden",
    );
    let stack = reader.recent_items("clipboard", 10).unwrap().remove(0);
    let expected = files.map(|p| p.canonicalize().unwrap());
    let resolved = reader
        .file_paths(stack.row_id)
        .unwrap()
        .into_iter()
        .map(|p| p.canonicalize().unwrap())
        .collect::<Vec<_>>();
    check(
        stack.is_stack && resolved == expected,
        "ordered file reference stack",
    );
    handle
        .update(cx, |s, window, cx| s.show(Zone::Clipboard, window, cx))
        .unwrap();
    check(
        wait_until(&handle, cx, |s| {
            s.shown && !s.loading && s.items().len() == 7
        })
        .await,
        "reopen reflects hidden writes",
    );
    board.clearContents();
    key(panel, "1", 18, true);
    check(
        wait_until(&handle, cx, |s| !s.shown).await
            && (0..2).all(|i| {
                data(&board, i, "public.file-url")
                    .and_then(|bytes| {
                        url::Url::parse(std::str::from_utf8(&bytes).ok()?)
                            .ok()?
                            .to_file_path()
                            .ok()?
                            .canonicalize()
                            .ok()
                    })
                    .as_ref()
                    == Some(&expected[i])
            }),
        "Command-1 exports both file URLs",
    );
    let db = rusqlite::Connection::open(paths.database()).unwrap();
    db.execute_batch("CREATE TRIGGER fail_capture BEFORE INSERT ON item BEGIN SELECT RAISE(ABORT, 'fixture save failure'); END").unwrap();
    publish(&board, &[&[(TEXT, b"retry original")]]);
    check(
        wait_until(&handle, cx, |s| s.paused).await,
        "a failed write pauses capture",
    );
    publish(&board, &[&[(TEXT, b"unrelated while paused")]]);
    db.execute_batch("DROP TRIGGER fail_capture").unwrap();
    handle.update(cx, |sheet, _, cx| sheet.resume(cx)).unwrap();
    check(
        wait_until(&handle, cx, |_| {
            reader
                .search_items("clipboard", "retry original", 10)
                .unwrap()
                .len()
                == 1
        })
        .await,
        "resume retries original snapshot",
    );
    Timer::after(Duration::from_millis(650)).await;
    check(
        reader.recent_items("clipboard", 10).unwrap().len() == 8
            && reader
                .search_items("clipboard", "unrelated", 10)
                .unwrap()
                .is_empty(),
        "resume skipped unrelated clipboard changes",
    );
    board.clearContents();
}

async fn test_input(handle: WindowHandle<SheetWindow>, panel: &NSWindow, cx: &mut AsyncApp) {
    key(panel, "w", 13, false);
    key(panel, "a", 0, false);
    check(
        wait_until(&handle, cx, |s| s.query == "wa").await,
        "direct typing",
    );
    key(panel, "f", 3, true);
    key(panel, "r", 15, false);
    check(
        wait_until(&handle, cx, |s| s.query == "r").await,
        "Command-F and replace",
    );
    key(panel, "\t", 48, false);
    check(
        wait_until(&handle, cx, |s| {
            s.browse.scope == Scope::Shelf && s.query == "r"
        })
        .await,
        "Tab retains query",
    );
    key(panel, "\u{1b}", 53, false);
    check(
        wait_until(&handle, cx, |s| s.shown && s.query.is_empty()).await,
        "collapse search",
    );
    key(panel, "\u{1b}", 53, false);
    check(
        wait_until(&handle, cx, |s| !s.shown).await && !panel.isVisible(),
        "hide",
    );
    handle
        .update(cx, |s, window, cx| s.show(Zone::Clipboard, window, cx))
        .unwrap();
    check(
        wait_until(&handle, cx, |s| {
            s.shown && !s.loading && s.items().len() == 5
        })
        .await
            && panel.isVisible(),
        "reopen",
    );
    let context =
        NSTextInputContext::currentInputContext(MainThreadMarker::new().unwrap()).unwrap();
    let client = context.client();
    let automatic = ClientRange(NSNotFound as usize, 0);
    // SAFETY: AppKit accepts NSString and UTF-16 ranges for both callbacks.
    let _: () = unsafe {
        msg_send![&*client, setMarkedText: &*NSString::from_str("zhong"), selectedRange: ClientRange(5,0), replacementRange: automatic]
    };
    check(
        wait_until(&handle, cx, |s| s.query == "zhong").await && client.hasMarkedText(),
        "marked text after reopen",
    );
    // SAFETY: The active NSTextInputClient accepts an NSString for the marked range.
    let _: () = unsafe {
        msg_send![&*client, insertText: &*NSString::from_str("中🦀"), replacementRange: automatic]
    };
    // SAFETY: GPUIView returns the same range type for selectedRange.
    let caret: ClientRange = unsafe { msg_send![&*client, selectedRange] };
    check(
        wait_until(&handle, cx, |s| s.query == "中🦀").await
            && !client.hasMarkedText()
            && caret == ClientRange(3, 0),
        "commit composition once and locate UTF-16 caret",
    );
    key(panel, "\u{1b}", 53, false);
    check(
        wait_until(&handle, cx, |s| {
            s.query.is_empty() && !s.loading && s.items().len() == 5
        })
        .await,
        "restore full list",
    );
}

pub fn run(paths: AppPaths, destination: Option<PathBuf>, cleanup: impl FnOnce() + 'static) {
    run_checks(paths, destination, true, cleanup);
}

pub fn run_clipboard(paths: AppPaths, cleanup: impl FnOnce() + 'static) {
    run_checks(paths, None, false, cleanup);
}

fn run_checks(
    paths: AppPaths,
    destination: Option<PathBuf>,
    check_focus: bool,
    cleanup: impl FnOnce() + 'static,
) {
    Mac::isolate_smoke_preferences();
    Application::new().run(move |cx: &mut App| {
        TextInput::bind_keys(cx);
        let prior = frontmost();
        let handle = open_sheet(
            paths.clone(),
            Zone::Clipboard,
            SheetCardSize::Medium,
            Mac::prefers_simplified_chinese(),
            cx,
        )
        .unwrap();
        let panel = handle
            .update(cx, |sheet, window, _| {
                sheet.pasteboard = Some(NSPasteboard::pasteboardWithUniqueName());
                sheet.status = Some(StatusItem::install(sheet.chinese, true, |_| {}).unwrap());
                Mac::window(window).unwrap()
            })
            .unwrap();
        cx.spawn(async move |cx| {
            check(
                wait_until(&handle, cx, |sheet| {
                    !sheet.loading && sheet.items().len() == 5
                })
                .await,
                "load seeded cards",
            );
            Timer::after(Duration::from_millis(500)).await;
            if check_focus {
            let frame = panel.frame();
            let visible = panel.isVisible()
                && panel.isKeyWindow()
                && panel
                    .styleMask()
                    .contains(NSWindowStyleMask::NonactivatingPanel);
            let external =
                prior.is_some() && prior == frontmost() && prior != Some(std::process::id() as i32);
            println!("Sheet visible={} key={} nonactivating={} external={} height={}", panel.isVisible(),panel.isKeyWindow(),panel.styleMask().contains(NSWindowStyleMask::NonactivatingPanel),external,frame.size.height);
            check(
                visible && external && frame.size.height == 316.,
                "nonactivating key panel preserves foreground",
            );
            if let Some(path) = destination {
                capture(&panel, path);
            }
            test_input(handle, &panel, cx).await;
            } else {
                println!("Clipboard-only run. Foreground focus and IME checks require an unlocked desktop.");
            }
            test_clipboard(handle, &panel, &paths, cx).await;
            if check_focus { check(prior == frontmost(), "foreground preserved after dismissal"); }
            handle
                .update(cx, |sheet, _, _| {
                    sheet.capture_task = None;
                    sheet.maintenance_task = None;
                    sheet.monitor = None;
                    sheet.status = None;
                })
                .unwrap();
            Mac::clear_smoke_preferences();
            cleanup();
            let _ = cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
