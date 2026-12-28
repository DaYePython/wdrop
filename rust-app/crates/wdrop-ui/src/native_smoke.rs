//! Native regression harness, only linked by the `native-smoke` example.
use super::*;
use gpui::{AsyncApp, Timer, WindowHandle};
use objc2::{
    AnyThread, Encode, Encoding, MainThreadMarker, msg_send, rc::Retained, runtime::ProtocolObject,
};
use objc2_app_kit::{
    NSApplication, NSBitmapImageFileType, NSBitmapImageRep, NSButton, NSEvent,
    NSEventModifierFlags, NSEventType, NSView, NSWindow, NSWindowStyleMask, NSWorkspace,
};
use objc2_app_kit::{
    NSPasteboard, NSPasteboardItem, NSPasteboardWriting, NSTextInputClient, NSTextInputContext,
};
use objc2_foundation::{NSArray, NSData, NSNotFound, NSObjectProtocol};
use objc2_foundation::{NSDictionary, NSPoint, NSString};
use std::time::Duration;
use wdrop_persistence::{DatabaseReader, Representation};
use wdrop_platform::{ClipboardMonitor, PasteOutcome, PasteRequest, StatusItem};

pub use crate::management::smoke::run as run_management;
#[cfg(not(test))]
mod image_preview;
mod interactions;
#[cfg(not(test))]
pub use image_preview::run as run_image_preview;
#[cfg(not(test))]
pub use image_preview::run_library as run_image_preview_library;
mod receiver;
mod visual;
pub use visual::run as run_visual;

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
        if cmd
            && kind == NSEventType::KeyDown
            && app.keyWindow().is_none()
            && panel
                .firstResponder()
                .is_some_and(|view| view.performKeyEquivalent(&event))
        {
            println!("Dispatched ⌘{text} to the test window's first responder (no key window)");
            continue;
        }
        app.sendEvent(&event);
    }
}

#[allow(deprecated)]
pub(crate) fn capture(panel: &NSWindow, destination: PathBuf) {
    use objc2_core_graphics::{
        CGImage, CGRectNull, CGWindowImageOption, CGWindowListCreateImage, CGWindowListOption,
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
    let frame = panel.frame().size;
    let scale = panel.backingScaleFactor();
    let expected = (
        (frame.width * scale).round() as usize,
        (frame.height * scale).round() as usize,
    );
    let actual = (CGImage::width(Some(&image)), CGImage::height(Some(&image)));
    if actual != expected {
        fail(&format!(
            "Unexpected capture size {actual:?}, expected {expected:?} for {}",
            destination.display()
        ));
    }
    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
    write_png(&bitmap, destination);
}

fn write_png(bitmap: &NSBitmapImageRep, destination: PathBuf) {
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

pub(crate) fn fail(message: &str) -> ! {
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

fn press_button(view: &NSView, title: &str) -> bool {
    if let Some(button) = view.downcast_ref::<NSButton>()
        && button.title().to_string() == title
    {
        // SAFETY: Only click a button in this test panel's attached AppKit alert.
        unsafe { button.performClick(None) };
        return true;
    }
    view.subviews()
        .iter()
        .any(|child| press_button(&child, title))
}

async fn answer_save_prompt(
    handle: WindowHandle<SheetWindow>,
    panel: &NSWindow,
    title: &'static str,
    cx: &mut AsyncApp,
) {
    let previous = frontmost();
    println!(
        "Before prompt {title}: foreground={:?} key={}",
        frontmost(),
        panel.isKeyWindow()
    );
    let label = handle
        .update(cx, |sheet, window, cx| {
            sheet.prompt_retry(window, cx);
            sheet.t(title)
        })
        .unwrap();
    check(
        wait_until(&handle, cx, |s| s.shown && panel.attachedSheet().is_some()).await,
        "save alert stays attached to the visible Sheet",
    );
    // Exercise AppKit's activating alert path even when the panel stayed nonactivating.
    let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    check(
        wait_until(&handle, cx, |_| {
            frontmost() == Some(std::process::id() as i32)
        })
        .await,
        "attached alert activated Sheet process",
    );
    println!("Prompt displayed: foreground={:?}", frontmost());
    let alert = panel.attachedSheet().unwrap();
    check(press_button(&alert.contentView().unwrap(), label), title);
    check(
        wait_until(&handle, cx, |s| {
            s.shown && !s.save_prompt_open && panel.attachedSheet().is_none()
        })
        .await,
        "dismissing the alert keeps the Sheet open",
    );
    check(
        wait_until(&handle, cx, |_| {
            panel.isKeyWindow() && frontmost() == previous
        })
        .await,
        &format!("{title} restores the previous foreground app and key Sheet"),
    );
}

async fn test_clipboard(
    handle: WindowHandle<SheetWindow>,
    panel: &NSWindow,
    paths: &AppPaths,
    failure_image: Option<PathBuf>,
    check_focus: bool,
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
    {
        handle
            .update(cx, |s, _, cx| s.expand(stack.row_id, cx))
            .unwrap();
        check(
            wait_until(&handle, cx, |s| {
                s.expanded.is_some() && s.items().len() == 2
            })
            .await,
            "expand reference stack before Quick Look",
        );
        if check_focus {
            key(panel, " ", 49, false);
        } else {
            handle.update(cx, |s, _, cx| s.toggle_preview(cx)).unwrap();
        }
        check(
            wait_until(&handle, cx, |_| {
                NSApplication::sharedApplication(MainThreadMarker::new().unwrap())
                    .windows()
                    .iter()
                    .any(|w| {
                        if !w.isVisible() {
                            return false;
                        }
                        let Some(view) = w.contentView() else {
                            return false;
                        };
                        if !view.respondsToSelector(objc2::sel!(previewItem)) {
                            return false;
                        }
                        // SAFETY: QLPreviewView.previewItem is the assigned file URL.
                        let url: Option<Retained<objc2_foundation::NSURL>> =
                            unsafe { msg_send![&*view, previewItem] };
                        url.and_then(|url| url.to_file_path())
                            .and_then(|p| p.canonicalize().ok())
                            .as_ref()
                            == Some(&expected[0])
                            && (!check_focus || panel.isKeyWindow())
                    })
            })
            .await,
            "Quick Look receives first file URL and preserves key status when testing focus",
        );
        if check_focus {
            key(panel, "\u{1b}", 53, false);
            check(
                wait_until(&handle, cx, |s| {
                    s.quick_look.is_none() && s.expanded.is_some()
                })
                .await,
                "first Escape keeps stack open",
            );
            key(panel, "\u{1b}", 53, false);
        } else {
            handle
                .update(cx, |s, _, cx| {
                    s.toggle_preview(cx);
                    s.collapse(cx);
                })
                .unwrap();
        }
        check(
            wait_until(&handle, cx, |s| {
                s.shown && s.quick_look.is_none() && s.expanded.is_none()
            })
            .await,
            "close file preview then collapse stack",
        );
    }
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
        wait_until(&handle, cx, SheetWindow::pending_save_failure).await,
        "a failed write pauses capture",
    );
    publish(&board, &[&[(TEXT, b"unrelated while paused")]]);
    db.execute_batch("DROP TRIGGER fail_capture").unwrap();
    if check_focus {
        handle
            .update(cx, |sheet, window, cx| {
                sheet.show(Zone::Clipboard, window, cx)
            })
            .unwrap();
        check(
            wait_until(&handle, cx, |s| {
                s.shown && !s.loading && panel.isKeyWindow()
            })
            .await,
            "reopen with a pending save",
        );
        if let Some(path) = failure_image {
            Timer::after(Duration::from_millis(250)).await;
            capture(panel, path);
        }
        if let Some(root) = std::env::var_os("WDROP_PASTE_FIXTURE").map(PathBuf::from) {
            let previous = frontmost();
            let other = root.join("other");
            let pid = std::fs::read_to_string(other.join("ready"))
                .unwrap()
                .lines()
                .next()
                .unwrap()
                .parse::<i32>()
                .unwrap();
            let label = handle
                .update(cx, |sheet, window, cx| {
                    sheet.prompt_retry(window, cx);
                    sheet.t("Cancel")
                })
                .unwrap();
            check(
                wait_until(&handle, cx, |_| panel.attachedSheet().is_some()).await,
                "alert before intentional app switch",
            );
            let alert = panel.attachedSheet().unwrap();
            receiver::command(&other, "activate");
            check(
                wait_until(&handle, cx, |_| frontmost() == Some(pid)).await,
                "other receiver took foreground during alert",
            );
            check(
                press_button(&alert.contentView().unwrap(), label),
                "cancel after switch",
            );
            check(
                wait_until(&handle, cx, |s| {
                    !s.save_prompt_open
                        && !s.shown
                        && !panel.isVisible()
                        && frontmost() == Some(pid)
                })
                .await,
                "switch away dismisses Sheet and leaves chosen receiver frontmost",
            );
            receiver::command(&root.join("target"), "activate");
            check(
                wait_until(&handle, cx, |_| frontmost() == previous).await,
                "restore fixture target after switch",
            );
            handle
                .update(cx, |sheet, w, cx| sheet.show(Zone::Clipboard, w, cx))
                .unwrap();
            check(
                wait_until(&handle, cx, |s| {
                    !s.loading && panel.isKeyWindow() && s.pending_save_failure()
                })
                .await,
                "pending save survives switch",
            );
        }
        answer_save_prompt(handle, panel, "Cancel", cx).await;
        check(
            handle
                .read_with(cx, |s, _| s.pending_save_failure())
                .unwrap()
                && reader
                    .search_items("clipboard", "retry original", 1)
                    .unwrap()
                    .is_empty(),
            "cancel keeps the pending copy without retrying",
        );
        answer_save_prompt(handle, panel, "Retry Saving", cx).await;
    } else {
        handle
            .update(cx, |sheet, _, _| sheet.retry_pending_saves())
            .unwrap();
    }
    check(
        wait_until(&handle, cx, |_| {
            reader
                .search_items("clipboard", "retry original", 10)
                .unwrap()
                .len()
                == 1
        })
        .await,
        "retry saves the original snapshot",
    );
    Timer::after(Duration::from_millis(650)).await;
    check(
        reader.recent_items("clipboard", 10).unwrap().len() == 8
            && reader
                .search_items("clipboard", "unrelated", 10)
                .unwrap()
                .is_empty(),
        "retry skipped unrelated clipboard changes",
    );
    if check_focus {
        test_animated_preview(handle, panel, &board, cx).await;
    }
    handle
        .update(cx, |sheet, window, cx| sheet.hide(window, cx))
        .unwrap();
    board.clearContents();
}

fn image_scroll(sheet: &SheetWindow) -> Option<Retained<objc2_app_kit::NSScrollView>> {
    use objc2::Message;
    let scroll = sheet.quick_look.as_ref()?.canvas.as_ref()?.scroll();
    scroll.window()?.isVisible().then(|| scroll.retain())
}

async fn test_animated_preview(
    handle: WindowHandle<SheetWindow>,
    panel: &NSWindow,
    board: &NSPasteboard,
    cx: &mut AsyncApp,
) {
    use objc2_app_kit::NSImageView;
    let bytes = card_media::sample_webp();
    publish(board, &[&[("org.webmproject.webp", &bytes)]]);
    check(
        wait_until(&handle, cx, |s| {
            !s.loading
                && s.items()
                    .first()
                    .is_some_and(|item| item.kind == "image" && s.media.contains_key(&item.row_id))
        })
        .await,
        "animated WebP from the private pasteboard",
    );
    handle
        .update(cx, |s, _, cx| {
            s.selection.select(0);
            cx.notify();
        })
        .unwrap();
    key(panel, " ", 49, false);
    check(
        wait_until(&handle, cx, |sheet| image_scroll(sheet).is_some()).await,
        "Space opens the image canvas",
    );
    let scroll = handle
        .read_with(cx, |s, _| image_scroll(s))
        .unwrap()
        .unwrap();
    let window = scroll.window().unwrap();
    let view = scroll
        .documentView()
        .unwrap()
        .downcast::<NSImageView>()
        .unwrap();
    scroll.setMagnification(1.5);
    let before = view.image().unwrap();
    check(
        wait_until(&handle, cx, |_| {
            view.image()
                .is_some_and(|frame| !std::ptr::eq(&*frame, &*before))
        })
        .await
            && scroll.magnification() == 1.5,
        "frame changes preserve zoom",
    );
    window.orderOut(None);
    Timer::after(Duration::from_millis(250)).await;
    let paused = view.image().unwrap();
    Timer::after(Duration::from_millis(350)).await;
    check(
        std::ptr::eq(&*paused, &*view.image().unwrap()),
        "hidden preview stops playback",
    );
    window.orderFront(None);
    check(
        wait_until(&handle, cx, |_| {
            view.image()
                .is_some_and(|frame| !std::ptr::eq(&*frame, &*paused))
        })
        .await
            && scroll.magnification() == 1.5,
        "visible preview resumes at the same zoom",
    );
    key(panel, " ", 49, false);
    check(
        wait_until(&handle, cx, |s| {
            s.quick_look.is_none() && !window.isVisible()
        })
        .await,
        "Space closes the animated preview",
    );
}

async fn test_card_menu(
    handle: WindowHandle<SheetWindow>,
    panel: &NSWindow,
    cx: &mut AsyncApp,
    folder: Option<&std::path::Path>,
) {
    let writable = handle
        .update(cx, |s, _, _| std::mem::replace(&mut s.writable, true))
        .unwrap();
    for (label, sensitive, offset) in [
        ("Mark as Sensitive", true, 28.),
        ("Not Sensitive", false, 150.),
    ] {
        let (bounds, title) = handle
            .read_with(cx, |s, _| {
                (s.scroll.bounds_for_item(0).unwrap(), s.t(label))
            })
            .unwrap();
        let height = panel.contentView().unwrap().bounds().size.height;
        let click = NSPoint::new(
            f64::from(f32::from(bounds.left())) + offset,
            height - f64::from(f32::from(bounds.top())) - offset,
        );
        let expected = panel.convertPointToScreen(NSPoint::new(
            click.x,
            height - f64::from(f32::from(bounds.center().y)),
        ));
        let screenshot = folder.map(|dir| {
            dir.join(if sensitive {
                "ContextMenu.png"
            } else {
                "SensitiveMenu.png"
            })
        });
        let measured = Platform::select_next_menu_item(title, move |window| {
            if let Some(path) = &screenshot {
                // AppKit can keep the tracking window out of the Quartz window list.
                let view = window.contentView().unwrap();
                let bounds = view.bounds();
                let bitmap = view.bitmapImageRepForCachingDisplayInRect(bounds).unwrap();
                view.cacheDisplayInRect_toBitmapImageRep(bounds, &bitmap);
                write_png(&bitmap, path.clone());
            }
        });
        // GPUI maps Control-click to the same right-button event as a physical mouse.
        for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
            let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind,click,NSEventModifierFlags::Control,0.,panel.windowNumber(),None,1,1,1.).unwrap();
            panel.sendEvent(&event);
        }
        let applied = wait_until(&handle, cx, |s| {
            s.shown
                && s.items()
                    .first()
                    .is_some_and(|item| item.is_sensitive == sensitive)
                && s.hovered.is_none()
        })
        .await;
        check(applied, label);
        if sensitive && let Some(folder) = folder {
            visual::check_hover(handle, panel, cx, folder).await;
        }
        let actual = measured.try_recv().expect("visible AppKit card menu");
        println!("Card menu bottom left {actual:?}, expected {expected:?}");
        check(
            (actual.x - expected.x).abs() <= 1. && (actual.y - expected.y).abs() <= 1.,
            "right click x and card midline y",
        );
    }
    handle.update(cx, |s, _, _| s.writable = writable).unwrap();
}

async fn test_menu_and_copy_resilience(handle: WindowHandle<SheetWindow>, cx: &mut AsyncApp) {
    handle
        .update(cx, |s, window, cx| {
            s.writable = true;
            s.native = true;
            if !s.shown {
                s.show(Zone::Clipboard, window, cx);
            }
        })
        .unwrap();
    check(
        wait_until(&handle, cx, |s| {
            s.shown && !s.loading && s.items().len() >= 2
        })
        .await,
        "resilience test loads cards",
    );
    let board = handle
        .read_with(cx, |s, _| s.pasteboard.clone().unwrap())
        .unwrap();

    // Pure copy must not be discarded when another writer touches the pasteboard during export.
    let second = handle
        .read_with(cx, |s, _| s.items()[1].search_text.clone())
        .unwrap();
    handle
        .update(cx, |s, window, cx| {
            s.selection.select(1);
            s.export_selection(None, false, false, window, cx);
            publish(
                &board,
                &[&[("public.utf8-plain-text", b"interleaved copy")]],
            );
        })
        .unwrap();
    Timer::after(Duration::from_millis(500)).await;
    check(
        data(&board, 0, "public.utf8-plain-text").as_deref() == Some(second.as_bytes()),
        "pure copy completes even when the clipboard changes during export",
    );

    let target_row = handle.read_with(cx, |s, _| s.items()[1].row_id).unwrap();
    let copy_title = handle.read_with(cx, |s, _| s.t("Copy")).unwrap();
    let measured = Platform::select_next_menu_item(copy_title, |_| {});
    publish(
        &board,
        &[&[("public.utf8-plain-text", b"before menu copy")]],
    );
    handle
        .update(cx, |s, window, cx| {
            s.card_menu(target_row, point(px(40.), px(40.)), window, cx);
            s.refresh(true, cx);
        })
        .unwrap();
    let clicked = measured.recv().await.is_ok();
    check(clicked, "menu copy driver clicked during tracking");
    Timer::after(Duration::from_millis(600)).await;
    check(
        data(&board, 0, "public.utf8-plain-text").as_deref() == Some(second.as_bytes()),
        "menu Copy still writes the clicked card after a background refresh",
    );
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
        wait_until(&handle, cx, |s| !s.shown && !panel.isVisible()).await,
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
    run_checks(paths, destination, true, None, cleanup);
}

pub fn run_clipboard(paths: AppPaths, cleanup: impl FnOnce() + 'static) {
    run_checks(paths, None, false, None, cleanup);
}

pub fn run_motion(paths: AppPaths, frames: PathBuf, cleanup: impl FnOnce() + 'static) {
    run_checks(paths, None, false, Some(frames), cleanup);
}

fn run_checks(
    paths: AppPaths,
    destination: Option<PathBuf>,
    check_focus: bool,
    frames: Option<PathBuf>,
    cleanup: impl FnOnce() + 'static,
) {
    Platform::isolate_smoke_preferences();
    Application::new().run(move |cx: &mut App| {
        TextInput::bind_keys(cx);
        let prior = frontmost();
        let handle = open_sheet(
            paths.clone(),
            Zone::Clipboard,
            SheetCardSize::Medium,
            Platform::prefers_simplified_chinese(),
            true,
            cx,
        )
        .unwrap();
        let panel = handle
            .update(cx, |sheet, window, _| {
                sheet.pasteboard = Some(NSPasteboard::pasteboardWithUniqueName());
                sheet.status = Some(StatusItem::install(sheet.chinese, true, |_| {}).unwrap());
                Platform::window(window).unwrap()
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
            if let Some(folder) = frames {
                visual::motion_frames(handle, &panel, folder, cx).await;
                Platform::clear_smoke_preferences();
                cleanup();
                let _ = cx.update(|app| app.quit());
                return;
            }
            let failure_image = destination
                .as_ref()
                .map(|path| path.with_extension("save-failure.png"));
            if check_focus {
                let frame = panel.frame();
                let visible = panel.isVisible();
                let key = panel.isKeyWindow();
                let nonactivating = panel.styleMask().contains(NSWindowStyleMask::NonactivatingPanel);
                let current = frontmost();
                let external = prior.is_some() && prior == current && prior != Some(std::process::id() as i32);
                println!("Sheet visible={visible} key={key} nonactivating={nonactivating} foreground_preserved={external} height={}", frame.size.height);
                if NSWorkspace::sharedWorkspace().frontmostApplication().and_then(|app| app.bundleIdentifier())
                    .is_some_and(|id| id.to_string() == "com.apple.loginwindow") {
                    fail("loginwindow is in front. Run the focus check on an unlocked desktop. Use --clipboard-restart for the independent recovery check.");
                }
                check(
                    visible && key && nonactivating && external && frame.size.height == 316.,
                    "nonactivating key panel preserves foreground",
                );
                if let Some(path) = destination {
                    capture(&panel, path);
                }
                test_card_menu(handle, &panel, cx, None).await;
                test_input(handle, &panel, cx).await;
                if let Some(root) = std::env::var_os("WDROP_PASTE_FIXTURE") {
                    receiver::test(handle, &panel, PathBuf::from(root), cx).await;
                    interactions::test(handle, &panel, &paths, cx).await;
                }
            } else {
                println!("Clipboard-only run. Foreground focus and IME checks require an unlocked desktop.");
            }
            if !check_focus {
                let board = handle.update(cx, |sheet, window, cx| {
                    sheet.paste_transformed(crate::actions::TextTransform::Upper, window, cx);
                    sheet.pasteboard.clone().unwrap()
                }).unwrap();
                check(wait_until(&handle, cx, |s| !s.shown).await &&
                    data(&board, 0, "public.utf8-plain-text").as_deref() == Some(b"REVIEW IS FRIDAY AT 3 PM.\nBRING THE SECOND DRAFT AND THE NOTES FROM LAST TIME."),
                    "transformed export writes uppercase text to private board");
                handle.update(cx, |sheet, window, cx| sheet.show(Zone::Clipboard, window, cx)).unwrap();
                check(wait_until(&handle, cx, |s| !s.loading && s.items().first().is_some_and(|item| item.title == "Review is Friday at 3 PM.")).await,
                    "transformed export preserves original card after reopening");
                test_menu_and_copy_resilience(handle, cx).await;
            }
            test_clipboard(handle, &panel, &paths, failure_image, check_focus, cx).await;
            if check_focus {
                println!("After hide request: prior={prior:?} foreground={:?} self={} key={} visible={}",frontmost(),std::process::id(),panel.isKeyWindow(),panel.isVisible());
                check(wait_until(&handle,cx,|s| !s.shown && !panel.isKeyWindow() && !panel.isVisible()).await,"completed AppKit dismissal");
                println!("After orderOut: foreground={:?}",frontmost());
                check(prior == frontmost(), "foreground preserved after dismissal");
            }
            handle
                .update(cx, |sheet, _, _| {
                    sheet.capture_task = None;
                    sheet.maintenance_task = None;
                    sheet.monitor = None;
                    sheet.status = None;
                })
                .unwrap();
            Platform::clear_smoke_preferences();
            cleanup();
            let _ = cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

/// Run the recorder without requiring focus or keyboard access to any other app.
pub fn run_clipboard_restart(paths: AppPaths, fail_write: bool) {
    Platform::isolate_smoke_preferences();
    Application::new().run(move |cx: &mut App| {
        TextInput::bind_keys(cx);
        let handle = open_sheet(paths.clone(), Zone::Clipboard, SheetCardSize::Medium, false, true, cx).unwrap();
        let board = NSPasteboard::pasteboardWithUniqueName();
        let monitor = ClipboardMonitor::on_pasteboard(board.clone()).unwrap();
        handle.update(cx, |sheet, _, cx| {
            sheet.writable = true;
            sheet.start_monitor(monitor, Default::default(), cx);
        }).unwrap();
        cx.spawn(async move |cx| {
            const TEXT: &str = "public.utf8-plain-text";
            const REMOTE: &str = "com.apple.is-remote-clipboard";
            let reader = DatabaseReader::open(&paths.database()).unwrap();
            if fail_write {
                publish(&board, &[&[("public.html", b"<b>retry</b>"), (TEXT, b"retry original"), (REMOTE, b"1")]]);
                check(wait_until(&handle, cx, SheetWindow::pending_save_failure).await, "database failure pauses recording");
                check(reader.recent_items("clipboard", 10).unwrap().is_empty(), "failed capture rolled back");
                check(std::fs::read_dir(paths.clipboard_pending()).unwrap().count() == 1, "original copy staged before exit");
            } else {
                check(wait_until(&handle, cx, |sheet| {
                    sheet.items().len() == 1 && sheet.items()[0].title == "retry original"
                        && reader.recent_items("clipboard", 10).unwrap().len() == 1
                        && std::fs::read_dir(paths.clipboard_pending()).unwrap().next().is_none()
                }).await, "GPUI startup recovered the copy and removed its temporary files");
                let row = reader.recent_items("clipboard", 1).unwrap().remove(0);
                let formats = reader.representations(row.row_id).unwrap();
                check(row.title == "retry original" && row.source_app.as_deref() == Some(REMOTE)
                    && formats.len() == 2 && formats[0].data == b"<b>retry</b>" && formats[1].data == b"retry original",
                    "rich text, type order and source survived restart");
                let db = rusqlite::Connection::open(paths.database()).unwrap();
                db.execute_batch("CREATE TRIGGER blocked BEFORE INSERT ON item BEGIN SELECT RAISE(ABORT,'blocked'); END").unwrap();
                publish(&board, &[&[(TEXT, b"clear before resume"), (REMOTE, b"1")]]);
                check(wait_until(&handle, cx, SheetWindow::pending_save_failure).await, "capture resumes after recovery");
                publish(&board, &[&[(TEXT, b"changed while paused"), (REMOTE, b"1")]]);
                let cleared = handle.update(cx, |sheet, _, cx| sheet.clear_history(None, cx)).unwrap();
                cleared.recv().await.unwrap().unwrap();
                db.execute_batch("DROP TRIGGER blocked").unwrap();
                handle.update(cx, |sheet, _, _| sheet.retry_pending_saves()).unwrap();
                check(wait_until(&handle, cx, |sheet| !sheet.pending_save_failure() && sheet.items().is_empty()).await, "retry reflects the cleared history");
                publish(&board, &[&[(TEXT, b"new copy"), (REMOTE, b"1")]]);
                check(wait_until(&handle, cx, |_| {
                    let rows = reader.recent_items("clipboard", 10).unwrap();
                    rows.len() == 1 && rows[0].title == "new copy"
                }).await, "resume skips both cleared and paused copies");
            }
            board.clearContents();
            std::process::exit(0);
        }).detach();
    });
}
