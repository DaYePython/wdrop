use super::*;
use objc2::{runtime::AnyObject, sel};
use objc2_app_kit::{
    NSBezierPath, NSColor, NSFont, NSFontAttributeName, NSImage, NSPasteboardTypeString,
    NSScrollView, NSStringDrawing,
};
use objc2_foundation::{NSRect, NSSize};
use wdrop_persistence::DatabaseWriter;

#[allow(deprecated)]
fn picture() -> Vec<u8> {
    let size = NSSize::new(1600., 1000.);
    let image = NSImage::initWithSize(NSImage::alloc(), size);
    image.lockFocus();
    NSColor::whiteColor().setFill();
    NSBezierPath::fillRect(NSRect::new(NSPoint::ZERO, size));
    let label = NSString::from_str("Hello selectable world");
    let font = NSFont::systemFontOfSize(48.);
    // SAFETY: The font attribute takes an NSFont and drawing is on the main thread.
    unsafe {
        let attrs = NSDictionary::<_, AnyObject>::from_slices(&[NSFontAttributeName], &[&font]);
        label.drawAtPoint_withAttributes(NSPoint::new(200., 700.), Some(&attrs));
    }
    image.unlockFocus();
    image.TIFFRepresentation().unwrap().to_vec()
}

fn selection(window: &NSWindow) -> Option<String> {
    let responder = window.firstResponder()?;
    if !responder.respondsToSelector(sel!(writeSelectionToPasteboard:types:)) {
        return None;
    }
    let board = NSPasteboard::pasteboardWithUniqueName();
    // SAFETY: The responder implements NSServicesMenuRequestor. Use a private pasteboard.
    unsafe {
        let types = NSArray::from_slice(&[NSPasteboardTypeString]);
        let ok: bool = msg_send![&*responder, writeSelectionToPasteboard: &*board, types: &*types];
        let text = board
            .stringForType(NSPasteboardTypeString)
            .map(|s| s.to_string());
        let _: () = msg_send![&*board, releaseGlobally];
        if ok { text } else { None }
    }
}

async fn verify(scroll: &NSScrollView) {
    let window = scroll.window().unwrap();
    let view = scroll.documentView().unwrap();
    let overlay = || {
        view.subviews().iter().any(|child| {
            child
                .class()
                .name()
                .to_string_lossy()
                .contains("ImageAnalysisOverlayView")
        })
    };
    for _ in 0..300 {
        if overlay() {
            break;
        }
        Timer::after(Duration::from_millis(100)).await;
    }
    check(overlay(), "Live Text overlay on the decoded still");
    Timer::after(Duration::from_millis(350)).await;
    let point = |x, y| {
        let size = view.bounds().size;
        view.convertPoint_toView(
            NSPoint::new(x * size.width / 1600., y * size.height / 1000.),
            None,
        )
    };
    let mouse = |kind, p| {
        let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind, p, NSEventModifierFlags::empty(), objc2_foundation::NSProcessInfo::processInfo().systemUptime(), window.windowNumber(), None, 0, 1, 1.,
        ).unwrap();
        window.sendEvent(&event);
    };
    mouse(NSEventType::LeftMouseDown, point(205., 728.));
    for step in 1..=8 {
        mouse(
            NSEventType::LeftMouseDragged,
            point(205. + 275. * step as f64 / 8., 728.),
        );
        Timer::after(Duration::from_millis(20)).await;
    }
    mouse(NSEventType::LeftMouseUp, point(480., 728.));
    Timer::after(Duration::from_millis(150)).await;
    let text = selection(&window).unwrap_or_default();
    check(
        text.starts_with("Hello sel") && !text.contains("world"),
        "partial selection writes only the dragged text",
    );
    key(&window, "a", 0, true);
    check(
        selection(&window).as_deref() == Some("Hello selectable world"),
        "Command-A selects the text in the picture",
    );
    let fit = scroll.magnification();
    key(&window, "=", 24, true);
    check(
        scroll.magnification() > fit,
        "Command-+ after text selection",
    );
    key(&window, "=", 24, true);
    mouse(NSEventType::LeftMouseDown, point(570., 680.));
    mouse(
        NSEventType::LeftMouseDragged,
        NSPoint::new(10_000., 10_000.),
    );
    mouse(NSEventType::LeftMouseUp, NSPoint::new(10_000., 10_000.));
    let visible = scroll.contentView().bounds();
    check(
        visible.origin.x.abs() < 1. && visible.origin.y.abs() < 1.,
        "drag stops at image edges",
    );
    key(&window, "-", 27, true);
    check(
        (scroll.magnification() - fit * 1.25).abs() < 0.001,
        "Command-minus after a click on the image",
    );
    key(&window, "0", 29, true);
    check(
        (scroll.magnification() - fit).abs() < 0.001,
        "Command-0 fits the image",
    );
    key(&window, "\u{1b}", 53, false);
    Timer::after(Duration::from_millis(300)).await;
    check(
        !window.isVisible() && !overlay(),
        "Escape detaches the selection overlay",
    );
}

#[cfg(not(test))]
pub fn run(paths: AppPaths, cleanup: impl FnOnce() + 'static) {
    Platform::isolate_smoke_preferences();
    Application::new().run(move |cx| {
        let database = paths.database();
        let db = DatabaseWriter::open(&database).unwrap();
        db.save_clipboard(
            &[Representation {
                item_index: 0,
                type_id: "public.tiff".into(),
                data: picture(),
            }],
            None,
            None,
        )
        .unwrap();
        let item = DatabaseReader::open(&database)
            .unwrap()
            .recent_items("clipboard", 1)
            .unwrap()
            .remove(0);
        let sheet = open_sheet(
            paths,
            Zone::Clipboard,
            SheetCardSize::Medium,
            false,
            true,
            cx,
        )
        .unwrap();
        let panel = sheet
            .update(cx, |_, window, _| Platform::window(window).unwrap())
            .unwrap();
        cx.spawn(async move |cx| {
            check(
                wait_until(&sheet, cx, |s| {
                    !s.loading && s.items().first() == Some(&item)
                })
                .await,
                "load selectable still",
            );
            key(&panel, " ", 49, false);
            check(
                wait_until(&sheet, cx, |s| image_scroll(s).is_some()).await,
                "Sheet opens image preview",
            );
            let scroll = sheet
                .read_with(cx, |s, _| image_scroll(s))
                .unwrap()
                .unwrap();
            verify(&scroll).await;
            check(
                wait_until(&sheet, cx, |s| {
                    s.shown && s.quick_look.is_none() && panel.isKeyWindow()
                })
                .await,
                "return to Sheet after image preview",
            );
            Platform::clear_smoke_preferences();
            cleanup();
            let _ = cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

#[cfg(not(test))]
pub fn run_library(paths: AppPaths, cleanup: impl FnOnce() + 'static) {
    Platform::isolate_smoke_preferences();
    Application::new().run(move |cx| {
        let database = paths.database();
        let db = DatabaseWriter::open(&database).unwrap();
        db.save_clipboard(
            &[Representation {
                item_index: 0,
                type_id: "public.tiff".into(),
                data: picture(),
            }],
            None,
            None,
        )
        .unwrap();
        let item = DatabaseReader::open(&database)
            .unwrap()
            .recent_items("clipboard", 1)
            .unwrap()
            .remove(0);
        let scroll = management::smoke_image_preview(database, &item, cx);
        cx.spawn(async move |cx| {
            verify(&scroll).await;
            Platform::clear_smoke_preferences();
            cleanup();
            let _ = cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
