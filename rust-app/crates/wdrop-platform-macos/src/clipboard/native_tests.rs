// Private pasteboard fixture. Cargo runs a standalone doctest on the main thread.
use objc2::{AnyThread, DefinedClass, define_class, msg_send, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{
    NSPasteboard, NSRunningApplication, NSWorkspace, NSWorkspaceApplicationKey,
    NSWorkspaceDidDeactivateApplicationNotification, NSWorkspaceDidWakeNotification,
    NSWorkspaceSessionDidBecomeActiveNotification, NSWorkspaceSessionDidResignActiveNotification,
    NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{NSDictionary, NSObject, NSString};
use wdrop_platform_macos::ClipboardMonitor;

define_class!(
    #[unsafe(super(NSRunningApplication, NSObject))]
    #[ivars = (&'static str, &'static str)]
    #[name = "WdropFixtureSourceApp"]
    struct FixtureApp;

    impl FixtureApp {
        #[unsafe(method_id(bundleIdentifier))]
        fn identifier(&self) -> Retained<NSString> {
            NSString::from_str(self.ivars().0)
        }
        #[unsafe(method_id(localizedName))]
        fn app_name(&self) -> Retained<NSString> {
            NSString::from_str(self.ivars().1)
        }
    }
);

fn deactivate(id: &'static str, name: &'static str) {
    let app = FixtureApp::alloc().set_ivars((id, name));
    // SAFETY: This process-local notification uses NSWorkspace's application key
    // and an NSRunningApplication fixture. No running app is activated.
    unsafe {
        let app: Retained<FixtureApp> = msg_send![super(app), init];
        let info = NSDictionary::<NSString, AnyObject>::from_slices(
            &[NSWorkspaceApplicationKey],
            &[&*app],
        );
        let info = Retained::cast_unchecked::<NSDictionary>(info);
        NSWorkspace::sharedWorkspace()
            .notificationCenter()
            .postNotificationName_object_userInfo(
                NSWorkspaceDidDeactivateApplicationNotification,
                None,
                Some(&info),
            );
    }
}

fn main() {
    let board = NSPasteboard::pasteboardWithUniqueName();
    let mut monitor = ClipboardMonitor::on_pasteboard(board.clone()).unwrap();
    let copy = |text| {
        board.clearContents();
        board.setString_forType(
            &NSString::from_str(text),
            &NSString::from_str("public.utf8-plain-text"),
        );
    };
    let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
    // SAFETY: Post process-local workspace notifications with no sender.
    unsafe {
        workspace.postNotificationName_object(NSWorkspaceWillSleepNotification, None);
        copy("asleep");
        assert!(monitor.poll().is_none());
        workspace.postNotificationName_object(NSWorkspaceSessionDidResignActiveNotification, None);
        workspace.postNotificationName_object(NSWorkspaceDidWakeNotification, None);
        copy("inactive session");
        assert!(monitor.poll().is_none());
        copy("before activation");
        workspace.postNotificationName_object(NSWorkspaceSessionDidBecomeActiveNotification, None);
        assert!(monitor.poll().is_none());
        copy("first new copy");
        workspace.postNotificationName_object(NSWorkspaceDidWakeNotification, None);
    }
    assert_eq!(monitor.poll().unwrap().formats[0].data, b"first new copy");
    assert!(monitor.poll().is_none());
    copy("private");
    deactivate("com.apple.Passwords", "Passwords");
    deactivate("test.editor", "Editor");
    assert!(
        monitor.poll().is_none(),
        "ignored app switched away before the poll"
    );
    copy("from editor");
    deactivate("test.editor", "Editor");
    deactivate("com.apple.Passwords", "Passwords");
    let saved = monitor.poll().unwrap();
    assert_eq!(saved.source_app.as_deref(), Some("test.editor"));
    assert_eq!(saved.source_app_name.as_deref(), Some("Editor"));
    copy("stale");
    deactivate("com.apple.Passwords", "Passwords");
    copy("replacement");
    deactivate("test.writer", "Writer");
    assert_eq!(
        monitor.poll().unwrap().source_app.as_deref(),
        Some("test.writer")
    );
    policy(&board, &mut monitor);
    round_trip(&board, &mut monitor);
    size_limit(&board, &mut monitor);
    drop(monitor);
    unsafe {
        let _: () = objc2::msg_send![&*board, releaseGlobally];
    }
}

use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSColor, NSPasteboardItem, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSData};
use wdrop_domain::RegisteredPreferenceDefaults;
use wdrop_persistence::Representation;
use wdrop_platform_macos::write_to_pasteboard;

fn publish(board: &NSPasteboard, items: &[&[(&str, &[u8])]]) {
    let items: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = items
        .iter()
        .map(|formats| {
            let item = NSPasteboardItem::new();
            for (kind, bytes) in *formats {
                assert!(
                    item.setData_forType(&NSData::with_bytes(bytes), &NSString::from_str(kind))
                );
            }
            ProtocolObject::from_retained(item)
        })
        .collect();
    board.clearContents();
    assert!(board.writeObjects(&NSArray::from_retained_slice(&items)));
}

fn policy(board: &NSPasteboard, monitor: &mut ClipboardMonitor) {
    let text = ("public.utf8-plain-text", b"visible".as_slice());
    let source = "org.nspasteboard.source";
    let generated = ("org.nspasteboard.AutoGeneratedType", b"1".as_slice());
    let remote = ("com.apple.is-remote-clipboard", b"1".as_slice());
    let mut prefs = RegisteredPreferenceDefaults::default();
    for mark in [
        generated,
        ("org.nspasteboard.TransientType", b"1"),
        ("org.nspasteboard.ConcealedType", b"1"),
        (source, b"com.apple.Passwords"),
        (source, b"com.yepyeel.wdrop.rust.dev"),
    ] {
        publish(board, &[&[text], &[mark]]);
        assert!(monitor.poll().is_none(), "{}", mark.0);
    }
    publish(
        board,
        &[&[
            text,
            generated,
            ("org.example.wdrop-test-undeclared", b"private"),
        ]],
    );
    prefs.clipboard_records_auto_generated = true;
    monitor.apply_preferences(&prefs);
    assert_eq!(
        monitor.poll().unwrap().formats,
        [Representation::plain_text("visible")]
    );
    publish(board, &[&[text, remote]]);
    deactivate("com.apple.Passwords", "Passwords");
    let saved = monitor.poll().unwrap();
    assert_eq!(saved.source_app.as_deref(), Some(remote.0));
    assert_eq!(saved.source_app_name, None);
    publish(board, &[&[text, remote, (source, b"com.apple.Passwords")]]);
    assert!(monitor.poll().is_none());
    prefs.records_clipboard = false;
    monitor.apply_preferences(&prefs);
    publish(board, &[&[text]]);
    assert!(monitor.poll().is_none());
    prefs.records_clipboard = true;
    monitor.apply_preferences(&prefs);
    assert!(monitor.poll().is_none());
    publish(board, &[&[text]]);
    monitor.reset();
    assert!(monitor.poll().is_none());
}

fn round_trip(board: &NSPasteboard, monitor: &mut ClipboardMonitor) {
    let rich: &[(&str, &[u8])] = &[
        ("public.html", b"<b>rich</b>"),
        ("public.rtf", br"{\rtf1 rich}"),
        ("public.utf8-plain-text", b"rich"),
    ];
    let others: &[(&str, &[u8])] = &[
        ("public.url", b"https://example.com"),
        ("public.png", &[137, 80, 78, 71]),
        ("public.tiff", &[73, 73, 42, 0]),
    ];
    publish(board, &[rich, others]);
    deactivate("test.editor", "Editor");
    let snapshot = monitor.poll().unwrap();
    // AppKit may insert an external UTF-16 companion when RTF is present.
    for (index, original) in [rich, others].iter().enumerate() {
        let actual: Vec<_> = snapshot
            .formats
            .iter()
            .filter(|f| f.item_index == index && f.type_id != "public.utf16-external-plain-text")
            .map(|f| (f.type_id.as_str(), f.data.as_slice()))
            .collect();
        assert_eq!(actual, *original);
    }
    write_to_pasteboard(board, &snapshot.formats).unwrap();
    let items = board.pasteboardItems().unwrap();
    assert_eq!(items.len(), 2);
    for (index, item) in items.iter().enumerate() {
        let expected = snapshot.formats.iter().filter(|f| f.item_index == index);
        for (position, format) in expected.enumerate() {
            let ty = item.types().objectAtIndex(position);
            assert_eq!(ty.to_string(), format.type_id);
            assert_eq!(item.dataForType(&ty).unwrap().to_vec(), format.data);
        }
    }
    assert!(monitor.poll().is_none());
    let color: Retained<ProtocolObject<dyn NSPasteboardWriting>> = ProtocolObject::from_retained(
        NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 0.0, 0.5, 1.0),
    );
    board.clearContents();
    assert!(board.writeObjects(&NSArray::from_retained_slice(&[color])));
    let captured = monitor.poll().unwrap();
    let archived = captured
        .formats
        .iter()
        .find(|f| f.type_id == "com.apple.cocoa.pasteboard.color")
        .unwrap();
    write_to_pasteboard(board, &captured.formats).unwrap();
    assert_eq!(
        board
            .dataForType(&NSString::from_str(&archived.type_id))
            .unwrap()
            .to_vec(),
        archived.data
    );
    assert!(monitor.poll().is_none());
    const FILE: &str = "public.file-url";
    let first = b"file:///tmp/wdrop%20fixture.txt";
    let second = b"file:///tmp/%E4%B8%AD.txt";
    publish(
        board,
        &[
            &[
                (FILE, first),
                ("public.utf8-plain-text", b"ignore companion"),
            ],
            &[(FILE, second)],
        ],
    );
    let captured = monitor.poll().unwrap();
    assert!(captured.formats.is_empty());
    assert_eq!(
        captured.file_paths,
        [
            std::path::Path::new("/tmp/wdrop fixture.txt"),
            std::path::Path::new("/tmp/中.txt")
        ]
    );
}

fn size_limit(board: &NSPasteboard, monitor: &mut ClipboardMonitor) {
    monitor.apply_preferences(&RegisteredPreferenceDefaults {
        clipboard_maximum_item_size_mb: 1,
        ..Default::default()
    });
    const TEXT: &str = "public.utf8-plain-text";
    let long = "中".repeat(349_526);
    let html = format!("<p>{long}</p>");
    let image = vec![1; 1_048_577];
    for (kind, data) in [
        (TEXT, long.as_bytes()),
        ("public.html", html.as_bytes()),
        ("public.tiff", image.as_slice()),
    ] {
        publish(board, &[&[(kind, data)]]);
        deactivate("test.editor", "Editor");
        let snapshot = monitor
            .poll()
            .unwrap_or_else(|| panic!("lost oversized {kind}"));
        assert_eq!(snapshot.source_app.as_deref(), Some("test.editor"));
        assert_eq!(snapshot.formats.len(), 1);
        assert_eq!(snapshot.formats[0].type_id, kind);
        assert!(snapshot.formats[0].data == data);
    }
    let small = b"small image";
    publish(board, &[&[("public.tiff", &image), ("public.png", small)]]);
    let saved = monitor.poll().unwrap();
    assert_eq!(saved.formats.len(), 1);
    assert_eq!(saved.formats[0].data, small);
    // Only one text fallback is carried to the worker. UTF-8 has priority.
    publish(
        board,
        &[&[("public.html", html.as_bytes()), (TEXT, long.as_bytes())]],
    );
    let saved = monitor.poll().unwrap();
    assert_eq!(saved.formats.len(), 1);
    assert_eq!(saved.formats[0].type_id, TEXT);
    publish(
        board,
        &[&[("public.html", html.as_bytes()), (TEXT, b"short")]],
    );
    let saved = monitor.poll().unwrap();
    assert!(saved.formats.iter().any(|f| f.type_id == "public.html"));
    assert!(
        saved
            .formats
            .iter()
            .any(|f| f.type_id == TEXT && f.data == b"short")
    );
}
