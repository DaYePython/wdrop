use super::*;
use objc2_app_kit::{NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua};
use std::path::Path;
use wdrop_persistence::{DatabaseWriter, ManagementAction};

type Sheet = WindowHandle<SheetWindow>;

async fn shot(window: &NSWindow, folder: &Path, name: &str) {
    for _ in 0..7 {
        display_sheet(window);
        Timer::after(Duration::from_millis(60)).await;
    }
    if !window.isVisible() {
        fail(&format!("{name} window is hidden"));
    }
    capture(window, folder.join(format!("{name}.png")));
}

fn display_sheet(window: &NSWindow) {
    if let Some(view) = window.contentView() {
        for child in view.subviews().iter() {
            for layer_view in std::iter::once(child.clone()).chain(child.subviews().iter()) {
                if let Some(layer) = layer_view.layer() {
                    layer.setNeedsDisplay();
                    layer.displayIfNeeded();
                }
            }
        }
    }
}

pub(super) async fn motion_frames(
    handle: Sheet,
    panel: &NSWindow,
    folder: PathBuf,
    cx: &mut AsyncApp,
) {
    std::fs::create_dir_all(&folder).unwrap();
    let start = std::time::Instant::now();
    let mut index = 0;
    let mut render_times = Vec::new();
    for step in 0..13 {
        handle
            .update(cx, |sheet, window, cx| match step {
                0 | 12 => sheet.hide(window, cx),
                1 => sheet.show(Zone::Clipboard, window, cx),
                2 => sheet.step(1, false, cx),
                3 => sheet.step(1, true, cx),
                4 => sheet.step(0, false, cx),
                5 => sheet.choose(Choice::Kind(wdrop_domain::ItemKind::Link), cx),
                6 => sheet.choose(Choice::AllTypes, cx),
                7 => sheet.choose(Choice::View(Scope::Library), cx),
                8 => sheet.choose(Choice::View(Scope::Clipboard), cx),
                9 => sheet.focus_search(window, cx),
                10 => window.focus(&sheet.focus_handle),
                11 => sheet.step(2, false, cx),
                _ => unreachable!(),
            })
            .unwrap();
        let duration = match step {
            0 => 95,
            12 => 215,
            _ => 520,
        };
        let phase = std::time::Instant::now();
        while phase.elapsed() < Duration::from_millis(duration) {
            let before = std::time::Instant::now();
            display_sheet(panel);
            render_times.push(before.elapsed());
            Timer::after(Duration::from_millis(16)).await;
            if panel.isVisible() {
                capture(panel, folder.join(format!("frame-{index:04}.png")));
                index += 1;
            }
        }
        if step == 0 {
            check(
                handle
                    .read_with(cx, |sheet, _| {
                        !sheet.shown && sheet.motion.exiting() && !sheet.rows.is_empty()
                    })
                    .unwrap(),
                "dismissal retains the visible frame",
            );
        } else if step == 1 {
            check(
                handle
                    .read_with(cx, |sheet, _| {
                        sheet.shown
                            && !sheet.motion.exiting()
                            && !sheet.loading
                            && sheet.items().len() == 5
                    })
                    .unwrap()
                    && panel.isVisible()
                    && !panel.ignoresMouseEvents(),
                "reopening interrupts dismissal",
            );
        }
        if step == 5 {
            check(
                handle
                    .read_with(cx, |sheet, _| {
                        !sheet.loading
                            && sheet.items().len() == 1
                            && sheet.items()[0].kind == "link"
                    })
                    .unwrap(),
                "filtered result committed",
            );
        }
    }
    check(
        wait_until(&handle, cx, |sheet| {
            !sheet.shown && !sheet.motion.exiting() && sheet.rows.is_empty() && !panel.isVisible()
        })
        .await,
        "dismissal releases content",
    );
    render_times.sort_unstable();
    println!(
        "Forced AppKit layer display p95 {:?}",
        render_times[render_times.len() * 95 / 100]
    );
    println!(
        "Captured {index} frames in {:.3}s",
        start.elapsed().as_secs_f32()
    );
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
    let occluded = NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .and_then(|app| app.bundleIdentifier())
        .is_some_and(|id| id.to_string() == "com.apple.loginwindow");
    check(
        wait_until(&handle, cx, |s| {
            s.shown
                && panel.isVisible()
                && (occluded || panel.isKeyWindow())
                && !s.loading
                && s.items().len() == 7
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
