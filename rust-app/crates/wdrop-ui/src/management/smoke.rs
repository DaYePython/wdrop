//! Exercise the actual macOS window and its AppKit event path with a private store.
use super::*;
use crate::native_smoke::{capture, key};
use gpui::{AsyncApp, Timer, WindowHandle};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSPasteboard, NSWindow};
use objc2_foundation::NSPoint;
use std::time::Duration;
use wdrop_domain::PreferenceKey as Pref;
use wdrop_platform::StatusItem;

type Handle = WindowHandle<ManagementWindow>;
fn click(window: &NSWindow, x: f64, y: f64) {
    for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
        let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind,NSPoint::new(x,window.contentView().unwrap().bounds().size.height - y),NSEventModifierFlags::empty(),0.,window.windowNumber(),None,1,1,1.).unwrap();
        window.sendEvent(&event);
    }
}
async fn ready(
    handle: Handle,
    cx: &AsyncApp,
    label: &str,
    check: impl Fn(&ManagementWindow) -> bool,
) {
    for _ in 0..140 {
        Timer::after(Duration::from_millis(25)).await;
        if handle.read_with(cx, |m, _| check(m)).unwrap_or(false) {
            println!("PASS {label}");
            return;
        }
    }
    let _ = handle.read_with(cx, |m, _| {
        eprintln!(
            "Manager {:?}, query {:?}, total {}, error {:?}",
            m.section, m.query, m.total, m.error
        )
    });
    panic!("Timed out waiting for {label}");
}
async fn shot(window: &NSWindow, folder: &Option<PathBuf>, name: &str) {
    // GPUI suspends its display link for occluded windows. Ask the window's own
    // layer to display each frame, including asynchronous thumbnail results.
    for _ in 0..4 {
        Timer::after(Duration::from_millis(65)).await;
        for view in window.contentView().unwrap().subviews().iter() {
            let Some(layer) = view.layer() else { continue };
            layer.setNeedsDisplay();
            layer.displayIfNeeded();
        }
    }
    Timer::after(Duration::from_millis(60)).await;
    if let Some(folder) = folder {
        println!(
            "window key={} active={} occlusion={:?}",
            window.isKeyWindow(),
            Platform::is_application_active(),
            window.occlusionState()
        );
        let path = folder.join(format!("{name}.png"));
        capture(window, path.clone());
        if !name.eq_ignore_ascii_case("general") && folder.join("General.png").is_file() {
            assert!(
                std::fs::read(path).unwrap() != std::fs::read(folder.join("General.png")).unwrap(),
                "{name} still displays General"
            );
        }
    }
}

pub fn run(
    paths: AppPaths,
    folder: Option<PathBuf>,
    chinese: bool,
    cleanup: impl FnOnce() + 'static,
) {
    if let Some(folder) = &folder {
        std::fs::create_dir_all(folder).unwrap();
    }
    Platform::isolate_smoke_preferences();
    Application::new().run(move |cx| {
        if !chinese {
            use objc2_app_kit::{NSAppearance, NSAppearanceNameAqua, NSApplication};
            let app = NSApplication::sharedApplication(objc2::MainThreadMarker::new().unwrap());
            // SAFETY: NSAppearanceNameAqua is an immutable AppKit string constant.
            app.setAppearance(
                NSAppearance::appearanceNamed(unsafe { NSAppearanceNameAqua }).as_deref(),
            );
        }
        TextInput::bind_keys(cx);
        let sheet = open_sheet(
            paths.clone(),
            Zone::Clipboard,
            SheetCardSize::Medium,
            chinese,
            true,
            cx,
        )
        .unwrap();
        cx.set_global(Runtime(sheet));
        let panel = sheet
            .update(cx, |s, window, cx| {
                s.pasteboard = Some(NSPasteboard::pasteboardWithUniqueName());
                s.status = Some(StatusItem::install(chinese, true, |_| {}).unwrap());
                s.writable = true;
                s.apply_preferences(Default::default(), cx);
                Platform::window(window).unwrap()
            })
            .unwrap();
        cx.spawn(async move |cx| {
            Timer::after(Duration::from_millis(450)).await;
            key(&panel, ",", 43, true);
            Timer::after(Duration::from_millis(450)).await;
            let handle: Handle = cx
                .update(|app| {
                    app.windows()
                        .into_iter()
                        .find_map(|w| w.downcast::<ManagementWindow>())
                })
                .unwrap()
                .expect("Sheet Command-comma opens management");
            let window = handle
                .update(cx, |_, window, _| {
                    window.resize(size(px(1120.), px(720.)));
                    Platform::window(window).unwrap()
                })
                .unwrap();
            ready(handle, cx, "Sheet ⌘, opens General", |m| {
                m.section == Section::Settings(SettingsPage::General) && !m.loading
            })
            .await;
            assert!(window.isVisible() && !panel.isVisible());
            shot(&window, &folder, "General").await;
            cx.update(|app| crate::updates::release_fixture(0, false, app))
                .unwrap();
            shot(&window, &folder, "Update").await;
            cx.update(|app| {
                app.remove_global::<crate::updates::UpdateRuntime>();
                Platform::set_update_available(false);
                app.refresh_windows();
            })
            .unwrap();
            handle
                .update(cx, |m, _, cx| m.set_status_visible(false, cx))
                .unwrap();
            assert!(
                !sheet
                    .read_with(cx, |s, _| s.status.as_ref().unwrap().is_visible())
                    .unwrap()
            );
            handle
                .update(cx, |m, _, cx| m.set_status_visible(true, cx))
                .unwrap();
            assert!(Platform::preference_bool(
                "general.statusItemVisible",
                false
            ));
            println!("PASS native status item visibility and persistence");
            click(&window, 62., 56.);
            ready(handle, cx, "click Manage and load grid", |m| {
                m.section == Section::Library && m.total == 9 && !m.loading
            })
            .await;
            shot(&window, &folder, "Library").await;
            handle
                .update(cx, |m, _, cx| {
                    m.choose_filter(Some(Choice::Kind(wdrop_domain::ItemKind::Color)), cx)
                })
                .unwrap();
            ready(handle, cx, "filter on color", |m| {
                !m.loading && m.total == 2 && m.rows.iter().all(|row| row.kind == "color")
            })
            .await;
            shot(&window, &folder, "Filtered").await;
            handle
                .update(cx, |m, _, cx| m.choose_filter(None, cx))
                .unwrap();
            ready(handle, cx, "clear filters", |m| !m.loading && m.total == 9).await;
            Timer::after(Duration::from_millis(100)).await;
            click(&window, 412., 115.);
            ready(handle, cx, "click a card", |m| m.selected.len() == 1).await;
            handle
                .update(cx, |m, _, cx| {
                    m.shows_inspector = true;
                    cx.notify()
                })
                .unwrap();
            shot(&window, &folder, "Inspector").await;
            handle
                .update(cx, |m, _, cx| {
                    m.shows_inspector = false;
                    let id = m.collections.iter().find(|c| c.item_count == 3).unwrap().id;
                    m.set_section(Section::Collection(id), cx);
                })
                .unwrap();
            ready(handle, cx, "collection membership", |m| {
                !m.loading && m.total == 3
            })
            .await;
            shot(&window, &folder, "Collection").await;
            handle
                .update(cx, |m, _, cx| {
                    m.set_section(Section::Category("meeting_notes".into()), cx)
                })
                .unwrap();
            ready(handle, cx, "category scope", |m| !m.loading && m.total == 2).await;
            shot(&window, &folder, "Category").await;
            handle
                .update(cx, |m, _, cx| m.set_section(Section::RecentlyDeleted, cx))
                .unwrap();
            ready(handle, cx, "recently deleted scope", |m| {
                !m.loading && m.total == 1
            })
            .await;
            shot(&window, &folder, "RecentlyDeleted").await;
            let archived = handle
                .update(cx, |m, _, cx| {
                    let item = &m.rows[0];
                    let id = (item.row_id, item.id.unwrap());
                    m.manage(vec![id], ManagementAction::Restore, cx);
                    id
                })
                .unwrap();
            ready(handle, cx, "restore from Recently Deleted", |m| {
                !m.loading && m.counts.library == 10 && m.total == 0
            })
            .await;
            handle
                .update(cx, |m, _, cx| m.set_section(Section::Library, cx))
                .unwrap();
            ready(handle, cx, "restored item visible in library", |m| {
                !m.loading && m.rows.iter().any(|r| r.id == Some(archived.1))
            })
            .await;
            handle
                .update(cx, |m, _, cx| {
                    m.select(archived.0, false, false, cx);
                    m.remove_selection(cx);
                })
                .unwrap();
            ready(handle, cx, "move selected item to Recently Deleted", |m| {
                !m.loading && m.total == 9 && m.counts.recently_deleted == 1
            })
            .await;
            handle
                .update(cx, |m, _, cx| {
                    m.shows_inspector = false;
                    m.set_section(Section::Clipboard, cx);
                })
                .unwrap();
            ready(handle, cx, "history uses list layout", |m| {
                !m.loading && m.layout == Layout::List && m.total == 3
            })
            .await;
            shot(&window, &folder, "History").await;
            key(&window, "f", 3, true);
            Timer::after(Duration::from_millis(100)).await;
            key(&window, "w", 13, false);
            ready(handle, cx, "⌘F searches history", |m| {
                m.query == "w" && !m.loading && m.total == 1
            })
            .await;
            key(&window, ",", 43, true);
            ready(handle, cx, "⌘, switches areas", |m| {
                m.area == Area::Settings
            })
            .await;
            click(&window, 62., 56.);
            ready(handle, cx, "return with the history search intact", |m| {
                m.section == Section::Clipboard && m.query == "w" && !m.loading && m.total == 1
            })
            .await;
            click(&window, 168., 56.);
            ready(handle, cx, "settings picker", |m| m.area == Area::Settings).await;
            Timer::after(Duration::from_millis(90)).await;
            assert!(
                handle
                    .update(cx, |m, window, _| m.sidebar_focus.is_focused(window))
                    .unwrap(),
                "area picker must focus sidebar"
            );
            for page in SETTINGS_GROUPS
                .into_iter()
                .flat_map(|(_, pages)| pages.iter().copied())
                .skip(1)
            {
                key(&window, "\u{f701}", 125, false);
                ready(handle, cx, &format!("sidebar ↓ to {page:?}"), |m| {
                    m.section == Section::Settings(page)
                })
                .await;
                if page == SettingsPage::Storage {
                    ready(handle, cx, "live usage totals", |m| {
                        m.storage_usage
                            .as_ref()
                            .is_some_and(|u| u.areas[0].1 == 3 && u.areas[2].1 == 9)
                    })
                    .await;
                }
                shot(&window, &folder, &format!("{page:?}")).await;
                if page == SettingsPage::Sheet {
                    handle
                        .update(cx, |m, _, cx| {
                            let key = gpui::Keystroke::parse("ctrl-alt-cmd-9").unwrap();
                            m.submit_shortcut(1, Some(&key), cx);
                            assert!(
                                m.shortcut_feedback().is_none() && !m.shortcut_label(1).is_empty()
                            );
                            m.submit_shortcut(2, Some(&key), cx);
                            assert!(
                                m.shortcut_feedback().is_some() && m.shortcut_label(2).is_empty()
                            );
                            m.clear_shortcut(1, cx);
                            assert!(m.shortcut_label(1).is_empty());
                        })
                        .unwrap();
                    println!("PASS register, reject duplicate, clear shortcut");
                }
            }
            handle
                .update(cx, |m, _, cx| {
                    m.settings_page(SettingsPage::Clipboard, cx);
                    m.set_preference_bool(Pref::RECORDS_CLIPBOARD, false, cx);
                    m.request_clear_history(None, &m.t("Clear all clipboard history?"), cx);
                })
                .unwrap();
            assert!(!Platform::clipboard_preferences().records_clipboard);
            shot(&window, &folder, "Confirmation").await;
            key(&window, "\u{1b}", 53, false);
            ready(handle, cx, "Escape cancels history deletion", |m| {
                m.confirmation.is_none() && m.counts.clipboard == 3
            })
            .await;
            handle
                .update(cx, |m, _, cx| {
                    m.request_clear_history(None, &m.t("Clear all clipboard history?"), cx);
                    m.resolve_confirmation(true, cx);
                    m.settings_page(SettingsPage::Storage, cx);
                })
                .unwrap();
            ready(
                handle,
                cx,
                "confirmed clear survives immediate navigation",
                |m| {
                    !m.storage_busy
                        && m.counts.clipboard == 0
                        && m.counts.library == 9
                        && m.storage_usage.as_ref().is_some_and(|u| u.areas[0].1 == 0)
                },
            )
            .await;
            handle
                .update(cx, |manager, _, cx| manager.edit_collection(None, cx))
                .unwrap();
            shot(&window, &folder, "CollectionInput").await;
            key(&window, "\r", 36, false);
            assert!(
                handle
                    .read_with(cx, |manager, _| manager.text_prompt.is_some())
                    .unwrap()
            );
            key(&window, "\u{1b}", 53, false);
            ready(
                handle,
                cx,
                "Escape cancels empty collection input",
                |manager| manager.text_prompt.is_none(),
            )
            .await;
            handle
                .update(cx, |manager, _, cx| manager.new_text(cx))
                .unwrap();
            shot(&window, &folder, "TextEditor").await;
            key(&window, "a", 0, false);
            key(&window, "\r", 36, false);
            key(&window, "b", 11, false);
            key(&window, "\r", 36, true);
            ready(
                handle,
                cx,
                "native multiline input saves with Command-Return",
                |manager| manager.text_prompt.is_none() && !manager.mutation_busy,
            )
            .await;
            let rows = loading::reader(&paths.database())
                .unwrap()
                .recent_items("library", 100)
                .unwrap();
            assert!(rows.iter().any(|row| row.search_text == "a\nb"));
            handle
                .update(cx, |m, window, cx| {
                    m.settings_page(SettingsPage::Sheet, cx);
                    window.resize(size(px(760.), px(480.)));
                })
                .unwrap();
            shot(&window, &folder, "Compact").await;
            handle
                .update(cx, |_, window, _| window.remove_window())
                .unwrap();
            Timer::after(Duration::from_millis(120)).await;
            cx.update(|app| {
                open_or_focus(
                    paths.database(),
                    true,
                    chinese,
                    Destination::LastViewed,
                    app,
                )
            })
            .unwrap();
            let reopened: Handle = cx
                .update(|app| {
                    app.windows()
                        .into_iter()
                        .find_map(|w| w.downcast::<ManagementWindow>())
                })
                .unwrap()
                .unwrap();
            ready(reopened, cx, "reopen last settings page", |m| {
                m.section == Section::Settings(SettingsPage::Sheet)
            })
            .await;
            reopened
                .update(cx, |_, window, _| window.remove_window())
                .unwrap();
            sheet
                .update(cx, |s, _, _| {
                    s.status = None;
                    s.monitor = None;
                    s.capture_task = None;
                    s.maintenance_task = None;
                })
                .unwrap();
            Platform::clear_smoke_preferences();
            cleanup();
            println!("PASS native management window and all 10 settings routes");
            let _ = cx.update(|app| app.quit());
        })
        .detach();
    });
}

pub(crate) async fn visual(directory: &Path, cx: &mut AsyncApp, populate: impl FnOnce()) {
    let folder = Some(directory.to_owned());
    Timer::after(Duration::from_millis(400)).await;
    let handle = cx
        .update(|app| {
            app.windows()
                .into_iter()
                .find_map(|w| w.downcast::<ManagementWindow>())
        })
        .unwrap()
        .unwrap();
    let window = handle
        .update(cx, |_, w, _| {
            w.resize(size(px(1120.), px(720.)));
            Platform::window(w).unwrap()
        })
        .unwrap();
    // The Swift baseline captures the Library and settings before seeding collections.
    ready(handle, cx, "empty Library", |m| {
        !m.loading && m.total == 0 && m.counts.clipboard == 2 && m.section == Section::Library
    })
    .await;
    for (layout, name) in [(Layout::Grid, "Library"), (Layout::List, "List")] {
        handle
            .update(cx, |m, _, cx| {
                m.shows_inspector = false;
                m.set_layout(layout, cx);
            })
            .unwrap();
        shot(&window, &folder, name).await;
    }
    // On macOS 27.3 the Swift table constrains the manager to 975 pt after switching to list.
    for (width, height, subfolder) in [
        (1120., 720., ""),
        (975., 480., "compact"),
        (760., 480., "minimum"),
    ] {
        let path = directory.join(subfolder);
        std::fs::create_dir_all(&path).unwrap();
        let output = Some(path);
        handle
            .update(cx, |_, w, _| w.resize(size(px(width), px(height))))
            .unwrap();
        for page in SETTINGS_GROUPS
            .into_iter()
            .flat_map(|(_, pages)| pages.iter().copied())
        {
            handle
                .update(cx, |m, _, cx| m.settings_page(page, cx))
                .unwrap();
            let mut name = format!("{page:?}");
            name[..1].make_ascii_lowercase();
            ready(handle, cx, &name, |m| {
                m.section == Section::Settings(page)
                    && (page != SettingsPage::Storage || m.storage_usage.is_some())
            })
            .await;
            shot(&window, &output, &name).await;
        }
        handle
            .update(cx, |m, _, cx| {
                m.settings_page(SettingsPage::Clipboard, cx);
                m.request_clear_history(None, &m.t("Clear all clipboard history?"), cx);
            })
            .unwrap();
        ready(handle, cx, "confirmation", |m| m.confirmation.is_some()).await;
        shot(&window, &output, "Confirmation").await;
        key(&window, "\u{1b}", 53, false);
        ready(handle, cx, "dismiss confirmation", |m| {
            m.confirmation.is_none() && m.counts.clipboard == 2
        })
        .await;
    }
    populate();
    handle
        .update(cx, |m, w, cx| {
            w.resize(size(px(1120.), px(720.)));
            m.set_section(Section::Library, cx);
        })
        .unwrap();
    ready(handle, cx, "populated Library", |m| {
        !m.loading && m.total == 7 && m.selected.is_empty()
    })
    .await;
    for (layout, inspect, name) in [
        (Layout::List, false, "PopulatedList"),
        (Layout::Grid, false, "PopulatedGrid"),
        (Layout::Grid, true, "InspectorGrid"),
    ] {
        handle
            .update(cx, |m, _, cx| {
                m.shows_inspector = inspect;
                m.set_layout(layout, cx);
            })
            .unwrap();
        shot(&window, &folder, name).await;
    }
    handle
        .update(cx, |m, _, cx| m.select(m.rows[0].row_id, false, false, cx))
        .unwrap();
    shot(&window, &folder, "InspectorSingle").await;
    key(&window, "a", 0, true);
    ready(handle, cx, "select all", |m| m.selected.len() == 7).await;
    shot(&window, &folder, "InspectorMulti").await;
    handle
        .update(cx, |m, _, cx| m.set_layout(Layout::List, cx))
        .unwrap();
    ready(handle, cx, "preserve selection in list", |m| {
        m.selected.len() == 7
    })
    .await;
    shot(&window, &folder, "InspectorList").await;
    handle
        .update(cx, |m, _, cx| m.set_section(Section::Clipboard, cx))
        .unwrap();
    ready(handle, cx, "History", |m| {
        !m.loading && m.total == 2 && m.layout == Layout::List && m.selected.is_empty()
    })
    .await;
    shot(&window, &folder, "History").await;
    handle.update(cx, |_, w, _| w.remove_window()).unwrap();
    wait_for_accessory(&window).await;
}

pub(crate) async fn visual_onboarding(directory: &Path, cx: &mut AsyncApp) {
    let folder = Some(directory.to_owned());
    cx.update(|app| onboarding::start(false, app)).unwrap();
    Timer::after(Duration::from_millis(500)).await;
    let app =
        objc2_app_kit::NSApplication::sharedApplication(objc2::MainThreadMarker::new().unwrap());
    let welcome = app
        .windows()
        .iter()
        .find(|w| w.isVisible() && w.frame().size.width == 440.)
        .expect("visible welcome window");
    use wdrop_platform::GuideOutcome::*;
    for (outcome, name) in [
        (Cancelled, "Onboarding"),
        (Granted, "OnboardingDisk"),
        (Finished, "OnboardingGranted"),
    ] {
        cx.update(|app| onboarding::preview_permission(outcome, app))
            .unwrap();
        shot(&welcome, &folder, name).await;
    }
    key(&welcome, "\u{1b}", 53, false);
    wait_for_accessory(&welcome).await;
}

async fn wait_for_accessory(window: &NSWindow) {
    let app =
        objc2_app_kit::NSApplication::sharedApplication(objc2::MainThreadMarker::new().unwrap());
    for _ in 0..80 {
        Timer::after(Duration::from_millis(25)).await;
        if !window.isVisible()
            && app.activationPolicy() == objc2_app_kit::NSApplicationActivationPolicy::Accessory
            && !app.isActive()
        {
            return;
        }
    }
    crate::native_smoke::fail("The previous window did not yield application focus");
}
