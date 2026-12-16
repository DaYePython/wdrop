//! Exercise the AppKit selectors in process with a private pasteboard.
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::AnyObject,
};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSDragOperation, NSEventMask, NSPanel, NSPasteboard, NSView,
    NSWindowStyleMask,
};
use objc2_foundation::{
    NSArray, NSDate, NSDefaultRunLoopMode, NSObject, NSPoint, NSRect, NSSize, NSString, NSURL,
    ns_string,
};
use std::{
    cell::Cell,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use wdrop_domain::{StorageMode, Zone};
use wdrop_persistence::{DatabaseReader, DatabaseWriter, Representation};
use wdrop_platform_macos::write_to_pasteboard;
use wdrop_platform_macos::{PlatformCapabilities as Mac, StatusItem, StatusItemDropHost};

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = (Retained<NSPasteboard>, Cell<NSPoint>)]
    #[name = "WdropFixtureDrag"]
    struct Drag;
    impl Drag {
        #[unsafe(method_id(draggingPasteboard))]
        fn board(&self) -> Retained<NSPasteboard> { self.ivars().0.clone() }
        #[unsafe(method_id(draggingSource))]
        fn source(&self) -> Option<Retained<AnyObject>> { None }
        #[unsafe(method(draggingLocation))]
        fn location(&self) -> NSPoint { self.ivars().1.get() }
        #[unsafe(method(draggingSourceOperationMask))]
        fn mask(&self) -> NSDragOperation { NSDragOperation::Copy | NSDragOperation::Link }
    }
);

fn main() {
    autoreleasepool(|_| {
        let mtm = MainThreadMarker::new().unwrap();
        let app = NSApplication::sharedApplication(mtm);
        Mac::isolate_smoke_preferences();
        let board = NSPasteboard::pasteboardWithUniqueName();
        let fixture = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(fixture.path(), b"private drop bytes").unwrap();
        let store = tempfile::tempdir().unwrap();
        let db = store.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&db).unwrap();
        let collection = writer.create_collection("Reading").unwrap();
        let reader = DatabaseReader::open(&db).unwrap();
        let url = NSURL::from_file_path(fixture.path()).unwrap();
        assert!(board.setString_forType(
            &url.absoluteString().unwrap(),
            ns_string!("public.file-url")
        ));
        let mut status = StatusItem::install(false, true, |_| {}).unwrap();
        let (sender, received) = async_channel::unbounded();
        status.install_imports(move |incoming| sender.try_send(incoming).is_ok());
        let provider = app.servicesProvider().unwrap();
        let mut error: *mut NSString = std::ptr::null_mut();
        let data: Option<&NSString> = None;
        // SAFETY: these are the two selectors registered by the installed Services provider.
        unsafe {
            let _: () = msg_send![&provider, addToShelf: &*board, userData: data, error: &mut error as *mut _];
            assert!(error.is_null());
            let _: () = msg_send![&provider, pinToLibrary: &*board, userData: data, error: &mut error as *mut _];
            assert!(error.is_null());
        }
        for expected in [
            (Zone::Shelf, StorageMode::Reference),
            (Zone::Library, StorageMode::Copy),
        ] {
            let item = received.try_recv().unwrap();
            assert_eq!((item.zone, item.mode), expected);
            assert_eq!(item.copy.source_app.as_deref(), Some("com.apple.finder"));
            assert_eq!(item.copy.file_paths, [fixture.path()]);
        }
        let frame = NSRect::new(NSPoint::ZERO, NSSize::new(1000., 316.));
        let parent = NSView::initWithFrame(NSView::alloc(mtm), frame);
        let content = NSView::initWithFrame(NSView::alloc(mtm), frame);
        parent.addSubview(&content);
        status.install_sheet_drops(&content, move || {
            vec![(collection.into_bytes(), "Reading".into(), "blue".into())]
        });
        // SAFETY: the fixture retains the parent throughout this scope.
        let view = unsafe { content.superview() }.unwrap();
        let drag = Drag::alloc(mtm).set_ivars((board.clone(), Cell::new(NSPoint::new(200., 150.))));
        // SAFETY: the fixture implements the NSDraggingInfo methods used by both destinations.
        unsafe {
            let drag: Retained<Drag> = msg_send![super(drag), init];
            let delegate = status.status_window().unwrap().delegate().unwrap();
            let operation: NSDragOperation = msg_send![&delegate, draggingEntered: &*drag];
            assert_eq!(operation, NSDragOperation::Link);
            let accepted: bool = msg_send![&delegate, performDragOperation: &*drag];
            assert!(accepted);
            let item = received.try_recv().unwrap();
            assert!(!item.from_sheet);
            assert_eq!(
                (item.zone, item.mode),
                (Zone::Shelf, StorageMode::Reference)
            );
            let operation: NSDragOperation = msg_send![&view, draggingEntered: &*drag];
            assert_eq!(operation, NSDragOperation::Link);
            let _: () = msg_send![&view, draggingExited: &*drag];
            let accepted: bool = msg_send![&view, performDragOperation: &*drag];
            assert!(!accepted && received.is_empty());
            let operation: NSDragOperation = msg_send![&view, draggingEntered: &*drag];
            assert_eq!(operation, NSDragOperation::Link);
            for (x, y, expected) in [
                (500., 150., NSDragOperation::empty()),
                (750., 150., NSDragOperation::Copy),
                (740., 75., NSDragOperation::Copy),
            ] {
                drag.ivars().1.set(NSPoint::new(x, y));
                let operation: NSDragOperation = msg_send![&view, draggingUpdated: &*drag];
                assert_eq!(operation, expected);
            }
            let accepted: bool = msg_send![&view, performDragOperation: &*drag];
            assert!(accepted);
            let item = received.try_recv().unwrap();
            assert!(item.from_sheet);
            assert_eq!(item.collection, Some(collection.into_bytes()));
            assert_eq!((item.zone, item.mode), (Zone::Library, StorageMode::Copy));
            let (row, _) = writer
                .file_lifecycle()
                .import_drop(
                    &item.copy.file_paths,
                    &item.copy.formats,
                    (item.zone, item.mode, Some(collection)),
                    (
                        item.copy.source_app.as_deref(),
                        item.copy.source_app_name.as_deref(),
                    ),
                    1048576,
                )
                .unwrap();
            assert_eq!(reader.collections().unwrap()[0].item_count, 1);
            drag.ivars().1.set(NSPoint::new(200., 150.));
            let filenames = ns_string!("NSFilenamesPboardType");
            let paths = NSArray::from_retained_slice(&[NSString::from_str(
                fixture.path().to_str().unwrap(),
            )]);
            board.clearContents();
            assert!(board.setPropertyList_forType(&paths, filenames));
            assert!(view.registeredDraggedTypes().containsObject(filenames));
            let operation: NSDragOperation = msg_send![&view, draggingEntered: &*drag];
            assert_eq!(operation, NSDragOperation::Link);
            let accepted: bool = msg_send![&view, performDragOperation: &*drag];
            assert!(accepted);
            let item = received.try_recv().unwrap();
            assert_eq!(item.copy.file_paths, [fixture.path()]);
            assert_eq!(
                (item.zone, item.mode),
                (Zone::Shelf, StorageMode::Reference)
            );
            fixture.close().unwrap();
            assert_eq!(
                std::fs::read(&reader.file_paths(row).unwrap()[0]).unwrap(),
                b"private drop bytes"
            );
            let mut png = std::io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(2, 2)
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
            for format in [
                Representation::plain_text("private note"),
                Representation {
                    type_id: "public.url".into(),
                    item_index: 0,
                    data: b"https://example.org/".to_vec(),
                },
                Representation {
                    type_id: "public.png".into(),
                    item_index: 0,
                    data: png.into_inner(),
                },
            ] {
                write_to_pasteboard(&board, std::slice::from_ref(&format)).unwrap();
                let op: NSDragOperation = msg_send![&view, draggingEntered: &*drag];
                assert_eq!(op, NSDragOperation::Copy);
                let accepted: bool = msg_send![&view, performDragOperation: &*drag];
                assert!(accepted);
                board.clearContents();
                let item = received.try_recv().unwrap();
                assert_eq!((item.zone, item.mode), (Zone::Shelf, StorageMode::Copy));
                assert!(item.copy.formats.contains(&format));
                let (row, _) = writer
                    .file_lifecycle()
                    .import_drop(
                        &[],
                        &item.copy.formats,
                        (item.zone, item.mode, None),
                        (
                            item.copy.source_app.as_deref(),
                            item.copy.source_app_name.as_deref(),
                        ),
                        1048576,
                    )
                    .unwrap();
                assert!(reader.representations(row).unwrap().contains(&format));
            }
            let op: NSDragOperation = msg_send![&delegate, draggingEntered: &*drag];
            assert!(op.is_empty());
            let _: () = msg_send![&provider, pinToLibrary: &*board, userData: data, error: &mut error as *mut _];
            assert!(!error.is_null() && received.is_empty());
        }
        if let Some(executable) = std::env::args_os().nth(1) {
            app.finishLaunching();
            let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
                NSPanel::alloc(mtm),
                NSRect::new(NSPoint::new(60., 140.), frame.size),
                NSWindowStyleMask::Titled,
                NSBackingStoreType::Buffered,
                false,
            );
            panel.setTitle(ns_string!("wdrop Shelf drop fixture"));
            panel.setHidesOnDeactivate(false);
            panel.setContentView(Some(&parent));
            panel.orderFrontRegardless();
            let shakes = std::rc::Rc::new(Cell::new(0));
            let observed = shakes.clone();
            status.watch_shakes(move |hover| {
                if hover.is_some_and(|hover| hover.promised == 2) {
                    observed.set(observed.get() + 1);
                }
            });
            let stop = store.path().join("stop");
            let mut source = std::process::Command::new(executable)
                .arg(std::process::id().to_string())
                .arg(&stop)
                .spawn()
                .unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(12);
            let pump = || {
                assert!(
                    std::time::Instant::now() < deadline,
                    "file promise timed out"
                );
                // SAFETY: NSDefaultRunLoopMode is a constant owned by Foundation.
                if let Some(event) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
                    NSEventMask::all(),
                    Some(&NSDate::dateWithTimeIntervalSinceNow(0.02)),
                    unsafe { NSDefaultRunLoopMode },
                    true,
                ) {
                    app.sendEvent(&event);
                }
            };
            while received.is_empty() {
                assert!(source.try_wait().unwrap().is_none());
                pump();
            }
            let item = received.try_recv().unwrap();
            assert_eq!((item.zone, item.mode), (Zone::Shelf, StorageMode::Copy));
            let (delivery, staging) = item.pending.expect("two file promises");
            while delivery.is_empty() {
                pump();
            }
            let files = delivery.try_recv().unwrap();
            assert!(!files.incomplete);
            assert_eq!(files.paths.len(), 2);
            std::fs::write(&stop, b"done").unwrap();
            assert!(source.wait().unwrap().success());
            panel.orderOut(None);
            assert_eq!(shakes.get(), 1, "global drag-shake detection");
            let (row, _) = writer
                .file_lifecycle()
                .import_drop(
                    &files.paths,
                    &[],
                    (item.zone, item.mode, None),
                    (
                        item.copy.source_app.as_deref(),
                        item.copy.source_app_name.as_deref(),
                    ),
                    1048576,
                )
                .unwrap();
            drop(staging);
            let saved = reader.file_paths(row).unwrap();
            let contents: Vec<_> = saved
                .iter()
                .map(|path| std::fs::read_to_string(path).unwrap())
                .collect();
            assert_eq!(contents, ["first.txt", "second.txt"]);
            println!(
                "PASS external AppKit provider, ordered promised attachments and owned Shelf bytes"
            );
        }
        let cancel = Arc::new(AtomicBool::new(false));
        status.set_import_cancel(Some(cancel.clone()));
        let menu = status.smoke_menu();
        let index = menu.indexOfItemWithTitle(ns_string!("Cancel Import"));
        assert!(index >= 0);
        menu.performActionForItemAtIndex(index);
        assert!(cancel.load(Ordering::Relaxed));
        status.set_import_cancel(None);
        let undo = std::rc::Rc::new(Cell::new(0));
        let count = undo.clone();
        status.offer_cut_undo(move || count.set(count.get() + 1));
        let menu = status.smoke_menu();
        let index = menu.indexOfItemWithTitle(ns_string!("Undo Move"));
        assert!(index >= 0);
        menu.performActionForItemAtIndex(index);
        assert_eq!(undo.get(), 1);
        assert!(
            status
                .smoke_menu()
                .indexOfItemWithTitle(ns_string!("Undo Move"))
                < 0
        );
        board.clearContents();
        println!(
            "PASS private pasteboard Finder selectors, status host, Sheet targets, owned copy, text, URL, PNG, cancel and undo"
        );
    });
}
