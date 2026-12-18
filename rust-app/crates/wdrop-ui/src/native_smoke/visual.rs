use super::*;
use objc2_app_kit::{NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua};
use std::path::Path;
use wdrop_persistence::{DatabaseWriter, ManagementAction};

type Sheet = WindowHandle<SheetWindow>;

async fn shot(window: &NSWindow, folder: &Path, name: &str) {
    Timer::after(Duration::from_millis(300)).await;
    if !window.isVisible() {
        fail(&format!("{name} window is hidden"));
    }
    capture(window, folder.join(format!("{name}.png")));
}

async fn move_pointer(handle: Sheet, panel: &NSWindow, cx: &mut AsyncApp, card: Option<usize>) {
    let (position, target) = handle
        .read_with(cx, |s, _| match card {
            Some(index) => (
                s.scroll.bounds_for_item(index).unwrap().center(),
                Some(s.items()[index].row_id),
            ),
            None => (point(px(20.), px(40.)), None),
        })
        .unwrap();
    let location = NSPoint::new(
        f64::from(f32::from(position.x)),
        panel.frame().size.height - f64::from(f32::from(position.y)),
    );
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::MouseMoved, location, NSEventModifierFlags::empty(), 0., panel.windowNumber(), None, 1, 0, 0.).unwrap();
    // The physical pointer can be outside this nonactivating panel during a fixture run.
    panel
        .contentView()
        .unwrap()
        .hitTest(location)
        .expect("Sheet view under the simulated pointer")
        .mouseMoved(&event);
    check(
        wait_until(&handle, cx, |s| s.hovered == target).await,
        "card hover",
    );
}

pub(super) async fn check_hover(handle: Sheet, panel: &NSWindow, cx: &mut AsyncApp, folder: &Path) {
    check(
        wait_until(&handle, cx, |s| {
            s.selection.ordered == [0] && s.media.contains_key(&s.items()[0].row_id)
        })
        .await,
        "selected sensitive preview",
    );
    shot(panel, folder, "SelectedSensitive").await;
    move_pointer(handle, panel, cx, Some(0)).await;
    shot(panel, folder, "HoverPin").await;
    move_pointer(handle, panel, cx, None).await;
    shot(panel, folder, "SelectedAfterHover").await;
    handle.update(cx, |s, _, cx| s.step(1, true, cx)).unwrap();
    check(
        wait_until(&handle, cx, |s| s.selection.ordered == [0, 1]).await,
        "sensitive card in multiple selection",
    );
    shot(panel, folder, "MultiSensitive").await;
    handle.update(cx, |s, _, cx| s.step(0, false, cx)).unwrap();
    check(
        wait_until(&handle, cx, |s| s.selection.ordered == [1]).await,
        "deselected sensitive card",
    );
    shot(panel, folder, "Masked").await;
    move_pointer(handle, panel, cx, Some(0)).await;
    shot(panel, folder, "Revealed").await;
    move_pointer(handle, panel, cx, None).await;
    shot(panel, folder, "MaskedAgain").await;
    handle.update(cx, |s, _, cx| s.step(-1, false, cx)).unwrap();
}

// Match the samples in SheetController.debugSeedCollectionCards.
fn populate_library(db: &DatabaseWriter) {
    let work = db.create_collection("工作").unwrap();
    let ideas = db.create_collection("灵感").unwrap();
    for (text, bundle, name, collection) in [
        ("没有集合的条目", "com.apple.Notes", "备忘录", None),
        ("属于工作集合", "com.apple.Safari", "Safari", Some(work)),
        ("改过名称的条目", "com.apple.finder", "访达", Some(work)),
        ("同时属于两个集合", "com.apple.Terminal", "终端", Some(work)),
        (
            "https://example.com/a",
            "com.apple.Safari",
            "Safari",
            Some(ideas),
        ),
        ("样本内容", "com.apple.Notes", "备忘录", Some(work)),
        ("富文本样本", "com.apple.Safari", "Safari", None),
    ] {
        let mut formats = vec![Representation::plain_text(text)];
        if text == "富文本样本" {
            formats.insert(
                0,
                Representation {
                    type_id: "public.rtf".into(),
                    item_index: 0,
                    data: br"{\rtf1\ansi\b \u23500?\u25991?\u26412?\u26679?\u26412?}".to_vec(),
                },
            );
        }
        let item = db
            .add_content(
                &formats,
                Zone::Library,
                collection,
                Some(bundle),
                Some(name),
            )
            .unwrap();
        let change = |action| db.manage(&[item], action).unwrap();
        match text {
            "同时属于两个集合" => change(ManagementAction::AddToCollection(ideas)),
            "改过名称的条目" => change(ManagementAction::Rename("我起的名称".into())),
            "样本内容" => {
                change(ManagementAction::Rename("不该看到的名称".into()));
                change(ManagementAction::SetSensitive(true));
            }
            _ => {}
        }
    }
}

async fn sheets(
    handle: Sheet,
    panel: &NSWindow,
    paths: &AppPaths,
    folder: &Path,
    cx: &mut AsyncApp,
) {
    check(
        wait_until(&handle, cx, |s| {
            !s.loading && s.items().is_empty() && s.error.is_none()
        })
        .await,
        "empty Clipboard",
    );
    shot(panel, folder, "Empty").await;
    handle.update(cx, |s, _, cx| s.pause(None, cx)).unwrap();
    shot(panel, folder, "Paused").await;
    handle
        .update(cx, |s, _, cx| {
            s.resume(cx);
            s.database = paths.root.join("absent.sqlite");
            s.refresh(false, cx);
        })
        .unwrap();
    check(
        wait_until(&handle, cx, |s| s.error.is_some()).await,
        "missing fixture database",
    );
    shot(panel, folder, "Error").await;
    let db = DatabaseWriter::open(&paths.database()).unwrap();
    for text in ["较早复制的文字", "较晚复制的文字"] {
        db.save_clipboard_text(text, Some("com.apple.Notes"), Some("备忘录"))
            .unwrap();
    }
    handle
        .update(cx, |s, _, cx| {
            s.database = paths.database();
            s.refresh(false, cx);
        })
        .unwrap();
    check(
        wait_until(&handle, cx, |s| !s.loading && s.items().len() == 2).await,
        "Clipboard cards",
    );
    // Drain the observer notification for the two inserts before tracking a menu.
    Timer::after(Duration::from_millis(550)).await;
    test_card_menu(handle, panel, cx, Some(folder)).await;
    handle
        .update(cx, |s, _, cx| {
            s.notice = None;
            s.step(1, false, cx);
        })
        .unwrap();
    shot(panel, folder, "ClipboardSheet").await;
    handle.update(cx, |s, _, cx| s.step(-1, true, cx)).unwrap();
    check(
        wait_until(&handle, cx, |s| s.selection.ordered.len() == 2).await,
        "multiple selection",
    );
    shot(panel, folder, "MultiSheet").await;
    handle
        .update(cx, |s, w, cx| {
            s.selection.select(1);
            s.edit_card(false, w, cx);
        })
        .unwrap();
    let (title, cancel) = handle
        .read_with(cx, |s, _| (s.t("Edit"), s.t("Cancel")))
        .unwrap();
    let editor = || {
        NSApplication::sharedApplication(MainThreadMarker::new().unwrap())
            .windows()
            .iter()
            .find(|w| w.isVisible() && w.title().to_string() == title)
    };
    check(
        wait_until(&handle, cx, |_| editor().is_some()).await,
        "card editor",
    );
    let dialog = editor().unwrap();
    shot(&dialog, folder, "EditCard").await;
    check(
        press_button(&dialog.contentView().unwrap(), cancel),
        "cancel edit",
    );
    check(
        wait_until(&handle, cx, |s| s.dialog_task.is_none()).await,
        "closed editor",
    );
    for (zone, name) in [(Zone::Shelf, "ShelfSheet"), (Zone::Library, "LibrarySheet")] {
        handle
            .update(cx, |s, _, cx| s.choose(Choice::View(zone.into()), cx))
            .unwrap();
        check(
            wait_until(&handle, cx, |s| {
                !s.loading
                    && s.browse.scope.zone() == zone
                    && s.items().is_empty()
                    && s.error.is_none()
            })
            .await,
            name,
        );
        shot(panel, folder, name).await;
    }
    handle
        .update(cx, |_, w, _| {
            Platform::show_fixture_drop(w);
            assert_eq!(Platform::shake_drop_accepted(w), Some(false));
        })
        .unwrap();
    shot(panel, folder, "DropMode").await;
    handle
        .update(cx, |_, w, _| Platform::end_sheet_drop(w))
        .unwrap();
}

async fn library(handle: Sheet, panel: &NSWindow, folder: &Path, cx: &mut AsyncApp) {
    handle
        .update(cx, |s, w, cx| s.show(Zone::Library, w, cx))
        .unwrap();
    check(
        wait_until(&handle, cx, |s| {
            s.shown && panel.isKeyWindow() && !s.loading && s.items().len() == 7
        })
        .await,
        "populated Library",
    );
    shot(panel, folder, "PopulatedLibrarySheet").await;
    move_pointer(handle, panel, cx, Some(0)).await;
    shot(panel, folder, "HoverLibrary").await;
    move_pointer(handle, panel, cx, None).await;
}

pub fn run(paths: AppPaths, folder: PathBuf, dark: bool, cleanup: impl FnOnce() + 'static) {
    std::fs::create_dir_all(&folder).unwrap();
    Platform::isolate_smoke_preferences();
    Application::new().run(move |cx| {
        let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
        // SAFETY: Both names are immutable AppKit constants.
        let style = unsafe {
            if dark {
                NSAppearanceNameDarkAqua
            } else {
                NSAppearanceNameAqua
            }
        };
        app.setAppearance(Some(&NSAppearance::appearanceNamed(style).unwrap()));
        TextInput::bind_keys(cx);
        let chinese = Platform::prefers_simplified_chinese();
        println!("Visual fixture chinese={chinese} dark={dark}");
        let handle = open_sheet(
            paths.clone(),
            Zone::Clipboard,
            SheetCardSize::Medium,
            chinese,
            true,
            cx,
        )
        .unwrap();
        cx.set_global(Runtime(handle));
        let panel = handle
            .update(cx, |s, w, _| {
                s.writable = true;
                s.pasteboard = Some(NSPasteboard::pasteboardWithUniqueName());
                let mut status = StatusItem::install(chinese, true, |_| {}).unwrap();
                status.install_imports(|_| false);
                status
                    .attach_drop_receiver(w, services::drop_collections(paths.database()))
                    .unwrap();
                s.status = Some(status);
                Platform::window(w).unwrap()
            })
            .unwrap();
        cx.spawn(async move |cx| {
            sheets(handle, &panel, &paths, &folder, cx).await;
            Platform::set_preference_bool(wdrop_domain::PreferenceKey::RECORDS_CLIPBOARD, false);
            handle
                .update(cx, |s, w, cx| {
                    s.open_manager(management::Destination::Manage, w, cx)
                })
                .unwrap();
            management::smoke::visual(&folder, cx, || {
                populate_library(&DatabaseWriter::open(&paths.database()).unwrap());
            })
            .await;
            library(handle, &panel, &folder, cx).await;
            handle.update(cx, |s, w, cx| s.hide(w, cx)).unwrap();
            management::smoke::visual_onboarding(&folder, cx).await;
            handle.update(cx, |s, _, _| s.status = None).unwrap();
            Platform::clear_smoke_preferences();
            cleanup();
            println!("PASS visual capture");
            let _ = cx.update(|app| app.quit());
        })
        .detach();
    });
}
