use super::{Context, ManagementAction, ManagementWindow};

pub(super) use crate::management_settings::controls::{
    button, choice_button, icon_button, row, section, switch,
};

impl ManagementWindow {
    pub(crate) fn settings_database(&self) -> &std::path::Path {
        &self.database
    }

    pub(crate) fn reload_usage(&mut self, cx: &mut Context<Self>) {
        self.refresh_storage(cx);
        cx.notify();
    }

    pub(crate) fn restore_storage_item(
        &mut self,
        row_id: i64,
        id: uuid::Uuid,
        cx: &mut Context<Self>,
    ) {
        if !self.storage_busy && self.confirmation.is_none() {
            self.manage(vec![(row_id, id)], ManagementAction::Restore, cx);
        }
    }

    pub(crate) fn permission_settings(
        &mut self,
        permission: wdrop_platform::GuidedPermission,
        cx: &mut Context<Self>,
    ) {
        if self.can_write() && !super::onboarding::open_from_privacy(permission, self.chinese, cx) {
            self.show_notice(self.t_value("Couldn't change this setting. Try again."), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Destination, ManagementWindow};
    use gpui::{
        Modifiers, ScrollDelta, ScrollWheelEvent, TestAppContext, VisualTestContext, point, px,
        size,
    };
    use wdrop_persistence::{DatabaseReader, DatabaseWriter, ItemQuery, QueryScope};
    use wdrop_platform::CAPABILITIES;

    fn click(cx: &mut VisualTestContext, name: &'static str) {
        let bounds = cx
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("Missing {name}"));
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
    }

    #[cfg(feature = "native-smoke")]
    #[gpui::test]
    fn ai_settings_inline_models_and_confirmations(cx: &mut TestAppContext) {
        use super::super::{Platform, intelligence};
        use crate::text_input::TextInput;
        use wdrop_intelligence::Provider;

        if !intelligence::in_fixture_process() {
            return;
        }
        Platform::isolate_smoke_preferences();
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        DatabaseWriter::open(&database).unwrap();
        cx.update(TextInput::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| {
            ManagementWindow::new(database, true, true, Destination::Settings, window, cx)
        });
        cx.simulate_resize(size(px(1040.), px(1080.)));
        cx.run_until_parked();
        click(cx, "nav-Settings(Classification)");
        let collapsed = cx.debug_bounds("clear-all-auto").unwrap().top();
        click(cx, "advanced");
        assert!(cx.debug_bounds("cutoff-60").is_some());
        assert!(cx.debug_bounds("clear-all-auto").unwrap().top() > collapsed);
        click(cx, "advanced");
        assert_eq!(cx.debug_bounds("clear-all-auto").unwrap().top(), collapsed);
        click(cx, "clear-all-auto");
        assert!(view.read_with(cx, |manager, _| manager.confirmation.is_some()));
        cx.simulate_keystrokes("escape");
        assert!(view.read_with(cx, |manager, _| manager.confirmation.is_none()));
        click(cx, "nav-Settings(Categories)");
        assert!(cx.debug_bounds("add-category").is_some());
        click(cx, "suggest-categories");
        click(cx, "classification.responses");
        click(cx, "server-0");
        cx.simulate_input("https://fixture.invalid/v1");
        click(cx, "edit-model-0");
        cx.simulate_input("decision-model");
        click(cx, "key-input-0");
        cx.update(|_, app| {
            app.write_to_clipboard(gpui::ClipboardItem::new_string("fixture-key".into()));
        });
        cx.simulate_keystrokes("secondary-v");
        cx.run_until_parked();
        click(cx, "save-key-0");
        assert!(cx.debug_bounds("remove-key-0").is_some());
        assert!(cx.debug_bounds("key-input-1").is_some());
        assert_eq!(
            Platform::preference_fields(Provider::ResponsesClassifier.fields()),
            ("decision-model".into(), "https://fixture.invalid/v1".into())
        );
        click(cx, "api-key-0");
        click(cx, "key-input-0");
        cx.simulate_input("discarded");
        click(cx, "cancel-key-0");
        click(cx, "generalModel.responses");
        click(cx, "key-input-1");
        cx.simulate_input("general-key");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(cx.debug_bounds("remove-key-1").is_some());
        click(cx, "edit-model-1");
        cx.simulate_input("general-model");
        click(cx, "generalModel.anthropic");
        assert_eq!(
            Platform::preference_fields(Provider::Responses.fields()).0,
            "general-model"
        );
        click(cx, "generalModel.responses");
        assert!(cx.debug_bounds("remove-key-1").is_some());
        click(cx, "remove-key-0");
        cx.simulate_resize(size(px(760.), px(480.)));
        for chinese in [true, false] {
            view.update(cx, |manager, cx| {
                manager.chinese = chinese;
                cx.notify();
            });
            cx.run_until_parked();
            let form = cx.debug_bounds("settings-form").unwrap();
            for (field, action) in [
                ("key-input-0", "save-key-0"),
                ("edit-model-0", "choose-0"),
                ("edit-model-1", "choose-1"),
            ] {
                let input = cx.debug_bounds(field).unwrap();
                let button = cx.debug_bounds(action).unwrap();
                assert!(input.left() > form.left() && input.size.width >= px(70.));
                assert!(input.right() <= button.left() && button.right() <= form.right());
            }
        }
        cx.simulate_resize(size(px(1040.), px(1080.)));
        cx.run_until_parked();
        click(cx, "edit-model-1");
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input("after-switch");
        click(cx, "nav-Settings(AgentAccess)");
        assert_eq!(
            Platform::preference_fields(Provider::Responses.fields()).0,
            "after-switch"
        );
        click(cx, "toggle-apps");
        assert!(cx.debug_bounds("agent-add-app").is_some());
        Platform::clear_smoke_preferences();
    }

    #[gpui::test]
    fn read_only_models_have_no_editable_fields(cx: &mut TestAppContext) {
        use super::super::SettingsPage;

        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        DatabaseWriter::open(&database).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            ManagementWindow::new(database, false, false, Destination::Settings, window, cx)
        });
        view.update(cx, |manager, cx| {
            manager.settings_page(SettingsPage::Models, cx)
        });
        cx.simulate_resize(size(px(760.), px(480.)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("test-model-0").is_some());
        assert!(cx.debug_bounds("edit-model-0").is_none());
        assert!(cx.debug_bounds("key-input-0").is_none());
    }

    #[cfg(all(feature = "native-smoke", target_os = "macos"))]
    #[gpui::test]
    fn settings_routes_preserve_defaults_and_return_from_model_setup(cx: &mut TestAppContext) {
        use super::super::{Platform, Section, SettingsPage, intelligence};
        use wdrop_domain::PreferenceKey as Pref;
        if !intelligence::in_fixture_process() {
            return;
        }
        Platform::isolate_smoke_preferences();
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("wdrop.sqlite");
        DatabaseWriter::open(&database).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            ManagementWindow::new(database, true, true, Destination::Settings, window, cx)
        });
        cx.simulate_resize(size(px(1040.), px(980.)));
        cx.run_until_parked();
        let page = |cx: &VisualTestContext| {
            view.read_with(cx, |m, _| match m.section {
                Section::Settings(page) => page,
                _ => panic!("Expected a settings page"),
            })
        };
        assert_eq!(page(cx), SettingsPage::General);
        // Without an installed status item the menu bar control must give feedback.
        click(cx, "status-visible");
        assert_eq!(
            view.read_with(cx, |m, _| m.notice.clone()).as_deref(),
            Some("不可用")
        );
        for (id, en, zh) in [
            ("nav-Settings(General)", "General", "通用"),
            ("nav-Settings(Sheet)", "Sheet", "底部栏"),
            ("nav-Settings(Clipboard)", "Clipboard", "剪贴板"),
            (
                "nav-Settings(ShelfAndLibrary)",
                "Shelf & Library",
                "暂存与库",
            ),
            ("nav-Settings(Storage)", "Storage", "存储空间"),
            (
                "nav-Settings(Privacy)",
                "Privacy & Permissions",
                "隐私与权限",
            ),
            (
                "nav-Settings(Classification)",
                "Smart Categories",
                "智能分类",
            ),
            ("nav-Settings(Categories)", "Category List", "类目列表"),
            ("nav-Settings(Models)", "Models", "模型"),
            ("nav-Settings(AgentAccess)", "Agent Access", "Agent 接入"),
        ] {
            click(cx, id);
            assert_eq!(page(cx).title(false), en);
            assert_eq!(page(cx).title(true), zh);
        }
        click(cx, "agent-access-enabled");
        assert!(!Platform::preference_bool(
            Pref::AGENT_ACCESS_ENABLED,
            false
        ));
        click(cx, "nav-Settings(Categories)");
        click(cx, "suggest-categories");
        assert_eq!(page(cx), SettingsPage::Models);
        click(cx, "ai-back");
        assert_eq!(page(cx), SettingsPage::Categories);
        click(cx, "nav-Settings(Classification)");
        click(cx, "smart-enable");
        assert_eq!(page(cx), SettingsPage::Models);
        assert!(!Platform::preference_bool(
            Pref::CLASSIFICATION_ENABLED,
            false
        ));
        click(cx, "ai-back");
        assert_eq!(page(cx), SettingsPage::Classification);
        click(cx, "nav-Settings(Clipboard)");
        assert!(Platform::preference_bool(Pref::RECORDS_CLIPBOARD, true));
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("space").unwrap(),
        });
        cx.run_until_parked();
        assert!(!Platform::preference_bool(Pref::RECORDS_CLIPBOARD, true));
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("space").unwrap(),
        });
        cx.run_until_parked();
        assert!(Platform::preference_bool(Pref::RECORDS_CLIPBOARD, true));
        assert!(cx.update(|_, app| super::super::focus_open_window(app)));
        assert_eq!(page(cx), SettingsPage::Clipboard);
        Platform::clear_smoke_preferences();
    }

    #[cfg(all(feature = "native-smoke", target_os = "macos"))]
    #[gpui::test]
    fn release_notes_tabs_and_reminders(cx: &mut TestAppContext) {
        use super::super::{Platform, intelligence};
        use crate::updates::{UpdateRuntime, release_fixture};

        if !intelligence::in_fixture_process() {
            return;
        }
        Platform::isolate_smoke_preferences();
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        DatabaseWriter::open(&database).unwrap();
        cx.update(|app| release_fixture(2, false, app));
        let (view, cx) = cx.add_window_view(|window, cx| {
            ManagementWindow::new(database, true, true, Destination::General, window, cx)
        });
        let displayed = |cx: &VisualTestContext| {
            cx.read_global::<UpdateRuntime, _>(|runtime, _| {
                runtime
                    .offer
                    .as_ref()
                    .filter(|offer| offer.expanded)
                    .map(|offer| offer.selected_notes().version.to_string())
            })
        };
        cx.simulate_resize(size(px(1040.), px(980.)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("release-body-1.5.3").is_some());
        assert!(cx.debug_bounds("release-tabs").is_none());
        assert!(Platform::update_available());
        click(cx, "auto-updates");
        cx.update(|_, app| release_fixture(0, false, app));
        cx.run_until_parked();
        assert!(!cx.read_global::<UpdateRuntime, _>(|runtime, _| runtime.automatic));
        assert!(cx.debug_bounds("release-tab-1.5.0").is_none());
        assert!(cx.debug_bounds("release-tab-1.5.1").is_some());
        click(cx, "release-tab-1.5.2");
        assert_eq!(displayed(cx).as_deref(), Some("1.5.2"));
        view.update(cx, |manager, cx| {
            manager.chinese = false;
            cx.notify();
        });
        cx.run_until_parked();
        let body = cx.debug_bounds("release-body-1.5.2").unwrap();
        assert!(body.size.height <= px(210.));
        let scroll = cx.read_global::<UpdateRuntime, _>(|runtime, _| {
            runtime.offer.as_ref().unwrap().body_scroll.clone()
        });
        cx.simulate_event(ScrollWheelEvent {
            position: body.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(-90.))),
            ..Default::default()
        });
        assert!(scroll.offset().y < px(0.));
        click(cx, "release-tab-1.5.1");
        assert_eq!(scroll.offset().y, px(0.));
        click(cx, "install-update");
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://github.com/example/wdrop/releases/tag/v1.5.3")
        );
        click(cx, "remind-later");
        assert_eq!(displayed(cx), None);
        assert!(Platform::update_available());
        click(cx, "check-for-updates");
        assert_eq!(displayed(cx).as_deref(), Some("1.5.3"));
        click(cx, "release-tab-1.5.1");
        click(cx, "skip-update");
        assert!(!Platform::update_available());
        cx.update(|_, app| release_fixture(0, false, app));
        cx.run_until_parked();
        assert_eq!(displayed(cx), None);
        cx.update(|_, app| release_fixture(0, true, app));
        assert_eq!(displayed(cx).as_deref(), Some("1.5.3"));
        cx.simulate_resize(size(px(760.), px(480.)));
        for chinese in [true, false] {
            view.update(cx, |manager, cx| {
                manager.chinese = chinese;
                cx.notify();
            });
            cx.run_until_parked();
            let form = cx.debug_bounds("settings-form").unwrap();
            for id in [
                "release-tabs",
                "release-body-1.5.3",
                "install-update",
                "skip-update",
            ] {
                let bounds = cx.debug_bounds(id).unwrap();
                assert!(bounds.left() >= form.left() && bounds.right() <= form.right());
            }
        }
        Platform::clear_smoke_preferences();
    }

    #[gpui::test]
    fn settings_routes_scroll_and_preview(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&database).unwrap();
        let item = writer.add_text("Storage preview fixture", None).unwrap();
        writer.mark_deleted(&[item]).unwrap();
        let reader = DatabaseReader::open(&database).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            ManagementWindow::new(database, true, false, Destination::Settings, window, cx)
        });
        cx.simulate_resize(size(px(1040.), px(680.)));
        cx.run_until_parked();
        assert_eq!(
            cx.debug_bounds("check-for-updates").is_some(),
            CAPABILITIES.updates.available()
        );
        assert_eq!(
            cx.debug_bounds("settings-form").unwrap().size.width,
            px(600.)
        );
        click(cx, "nav-Settings(Sheet)");
        for (index, selector) in [
            "record-shortcut-0",
            "record-shortcut-1",
            "record-shortcut-2",
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                cx.debug_bounds(selector).is_some(),
                CAPABILITIES.global_shortcuts.available()
            );
            if !CAPABILITIES.global_shortcuts.available() {
                continue;
            }
            click(cx, selector);
            assert!(view.read_with(cx, |manager, _| manager.shortcut_is_recording(index)));
            cx.simulate_keystrokes("escape");
            assert!(!view.read_with(cx, |manager, _| manager.shortcut_is_recording(index)));
        }
        assert_eq!(
            cx.debug_bounds("large").unwrap().size,
            size(px(52.), px(67.))
        );
        click(cx, "nav-Settings(Clipboard)");
        cx.simulate_resize(size(px(760.), px(480.)));
        cx.run_until_parked();
        let title = cx.debug_bounds("settings-title").unwrap();
        let history = cx.debug_bounds("clear-history").unwrap();
        assert!(history.bottom() > px(480.));
        cx.simulate_event(ScrollWheelEvent {
            position: point(px(420.), px(275.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-600.))),
            ..Default::default()
        });
        assert!(cx.debug_bounds("clear-history").unwrap().bottom() <= px(480.));
        assert!(cx.debug_bounds("settings-title").unwrap().top() < title.top());
        click(cx, "nav-Settings(Privacy)");
        assert_eq!(
            cx.debug_bounds("settings-title").unwrap().top(),
            title.top()
        );
        assert!(cx.debug_bounds("add-ignored-app").is_some());
        assert_eq!(
            cx.debug_bounds("open-full-disk-access").is_some(),
            CAPABILITIES.permission_guide.available()
        );
        click(cx, "nav-Settings(Clipboard)");
        assert_eq!(
            cx.debug_bounds("clear-history").unwrap().top(),
            history.top()
        );
        cx.simulate_resize(size(px(1040.), px(900.)));
        cx.run_until_parked();
        click(cx, "nav-Settings(ShelfAndLibrary)");
        click(cx, "show-storage");
        click(cx, "cleanup-rules");
        assert_eq!(
            cx.debug_bounds("reset-cut").is_some(),
            CAPABILITIES.native_dialogs.available()
        );
        click(cx, "show-storage");
        let before = cx.windows().len();
        cx.simulate_event(ScrollWheelEvent {
            position: point(px(520.), px(500.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-600.))),
            ..Default::default()
        });
        cx.run_until_parked();
        click(cx, "restore-storage-0");
        assert_eq!(cx.windows().len(), before);
        assert_eq!(reader.recent_items("library", 10).unwrap()[0].row_id, item);
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        click(cx, "largest-item-0");
        assert_eq!(cx.windows().len(), before + 1);
    }

    #[gpui::test]
    fn settings_retry_recovers_the_copy_without_resuming_recording(cx: &mut TestAppContext) {
        use crate::{AppPaths, Runtime, SheetWindow};
        use chrono::Utc;
        use wdrop_domain::{RegisteredPreferenceDefaults, SheetCardSize, Zone};
        use wdrop_persistence::{ClipboardQueue, PendingClipboardCapture, Representation};

        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths {
            root: dir.path().to_owned(),
        };
        let database = paths.database();
        DatabaseWriter::open(&database).unwrap();
        let db = rusqlite::Connection::open(&database).unwrap();
        db.execute_batch(
            "CREATE TRIGGER block_insert BEFORE INSERT ON item BEGIN
            SELECT RAISE(ABORT, 'fixture save failure'); END;",
        )
        .unwrap();
        let policy = RegisteredPreferenceDefaults {
            records_clipboard: false,
            ..Default::default()
        };
        let queue = ClipboardQueue::new(paths);
        queue
            .enqueue(PendingClipboardCapture {
                capture_id: uuid::Uuid::new_v4(),
                captured_at: Utc::now(),
                formats: vec![Representation::plain_text("recover from settings")],
                file_paths: vec![],
                source_app: None,
                source_app_name: None,
                allow_external_processing: true,
            })
            .unwrap();
        assert!(queue.flush(&policy, Utc::now()).is_err());
        drop(queue);

        let (sheet, _) = cx.add_window_view(|window, cx| {
            let mut sheet = SheetWindow::new(
                database.clone(),
                Zone::Clipboard,
                SheetCardSize::Medium,
                false,
                window,
                cx,
            );
            sheet.writable = true;
            sheet.apply_preferences(policy, cx);
            sheet.pause(None, cx);
            sheet
        });
        let handle = cx.windows()[0].downcast::<SheetWindow>().unwrap();
        cx.update(|app| app.set_global(Runtime(handle)));
        let (_, cx) = cx.add_window_view(|window, cx| {
            ManagementWindow::new(
                database.clone(),
                true,
                false,
                Destination::Settings,
                window,
                cx,
            )
        });
        cx.simulate_resize(size(px(1040.), px(900.)));
        cx.run_until_parked();
        click(cx, "nav-Settings(Clipboard)");
        let recording = wdrop_domain::PreferenceKey::RECORDS_CLIPBOARD;
        let recording_below_warning = cx.debug_bounds(recording).unwrap().top();
        db.execute_batch("DROP TRIGGER block_insert").unwrap();
        click(cx, "retry-saving");
        let rows = DatabaseReader::open(&database)
            .unwrap()
            .recent_items("clipboard", 10)
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "recover from settings");
        // GPUI retains old debug bounds for removed elements. The recording
        // control moves up when the warning above it disappears.
        assert!(cx.debug_bounds(recording).unwrap().top() < recording_below_warning);
        sheet.read_with(cx, |sheet, _| {
            assert!(sheet.manually_paused() && sheet.paused);
            assert!(!sheet.pending_save_failure());
        });
    }

    #[gpui::test]
    fn cleanup_preserves_active_items_and_waits_for_confirmation(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&database).unwrap();
        writer.add_text("Keep this note", None).unwrap();
        let deleted = writer.add_text("Discarded note", None).unwrap();
        writer.mark_deleted(&[deleted]).unwrap();
        let idle = writer.add_text("Idle item", None).unwrap();
        let active = writer.add_text("Active item", None).unwrap();
        let db = rusqlite::Connection::open(&database).unwrap();
        db.execute(
            "UPDATE item SET zone = 'shelf' WHERE rowID IN (?, ?)",
            [idle, active],
        )
        .unwrap();
        db.execute(
            "UPDATE item SET lastUsedAt = '2000-01-01 00:00:00.000' WHERE rowID = ?",
            [idle],
        )
        .unwrap();
        let thumbnails = directory.path().join("thumbnails");
        std::fs::create_dir_all(&thumbnails).unwrap();
        let thumbnail = thumbnails.join("cached.png");
        std::fs::write(&thumbnail, vec![1; 8192]).unwrap();
        let reader = DatabaseReader::open(&database).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            ManagementWindow::new(database, true, false, Destination::Settings, window, cx)
        });
        cx.simulate_resize(size(px(1040.), px(900.)));
        cx.run_until_parked();
        click(cx, "nav-Settings(Storage)");
        click(cx, "Cache");
        assert!(!thumbnail.exists());
        click(cx, "Idle Shelf Items");
        let shelf = reader.recent_items("shelf", 10).unwrap();
        assert_eq!(shelf.len(), 1);
        assert_eq!(shelf[0].row_id, active);
        click(cx, "Recently Deleted");
        assert!(view.read_with(cx, |manager, _| manager.confirmation.is_some()));
        cx.simulate_keystrokes("escape");
        assert!(view.read_with(cx, |manager, _| manager.confirmation.is_none()));
        let trash = ItemQuery::new(QueryScope::RecentlyDeleted, "", 10);
        assert_eq!(reader.query_items(&trash).unwrap().rows[0].row_id, deleted);
        click(cx, "Recently Deleted");
        assert!(view.read_with(cx, |manager, _| manager.confirmation.is_some()));
        view.update(cx, |manager, cx| manager.resolve_confirmation(true, cx));
        cx.run_until_parked();
        assert_eq!(reader.query_items(&trash).unwrap().total_count, 0);
        assert!(cx.debug_bounds("nothing-to-clean").is_some());
        assert_eq!(
            reader.recent_items("library", 10).unwrap()[0].title,
            "Keep this note"
        );
    }

    #[cfg(all(feature = "native-smoke", target_os = "macos"))]
    #[gpui::test]
    fn sheet_clipboard_shelf_and_privacy_preferences(cx: &mut TestAppContext) {
        use super::super::Platform;
        use wdrop_domain::{DEFAULT_IGNORED_APPS, PreferenceKey as Pref, SheetCardSize};

        struct SmokePreferences;
        impl Drop for SmokePreferences {
            fn drop(&mut self) {
                Platform::clear_smoke_preferences();
            }
        }
        Platform::isolate_smoke_preferences();
        let _preferences = SmokePreferences;
        Platform::set_preference_bool(Pref::HAS_EXPLAINED_CUT, true);
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        DatabaseWriter::open(&database).unwrap();
        let (_, cx) = cx.add_window_view(|window, cx| {
            ManagementWindow::new(database, true, true, Destination::Settings, window, cx)
        });
        cx.simulate_resize(size(px(1040.), px(1080.)));
        cx.run_until_parked();
        click(cx, "nav-Settings(Sheet)");
        click(cx, "lastUsed");
        assert_eq!(
            Platform::preference_string(Pref::SHEET_DEFAULT_TAB, ""),
            "lastUsed"
        );
        click(cx, "large");
        assert_eq!(Platform::sheet_card_size(), SheetCardSize::Large);
        click(cx, Pref::SHEET_HIDES_AFTER_DRAG);
        assert!(!Platform::preference_bool(
            Pref::SHEET_HIDES_AFTER_DRAG,
            true
        ));
        click(cx, "nav-Settings(Clipboard)");
        click(cx, Pref::CLIPBOARD_RECORDS_AUTO_GENERATED);
        assert!(Platform::clipboard_preferences().clipboard_records_auto_generated);
        click(cx, "nav-Settings(ShelfAndLibrary)");
        click(cx, "reset-cut");
        assert!(!Platform::preference_bool(Pref::HAS_EXPLAINED_CUT, true));
        click(cx, "nav-Settings(Privacy)");
        assert_eq!(
            Platform::clipboard_preferences().clipboard_ignored_apps,
            DEFAULT_IGNORED_APPS
        );
        click(cx, "remove-ignored-com.apple.Passwords");
        assert!(
            !Platform::clipboard_preferences()
                .clipboard_ignored_apps
                .iter()
                .any(|id| id == "com.apple.Passwords")
        );
        click(cx, Pref::FETCHES_LINK_TITLES);
        let since = Platform::preference_double(Pref::FETCHES_LINK_TITLES_SINCE, 0.);
        assert!(since > 0. && Platform::clipboard_preferences().fetches_link_titles);
        click(cx, Pref::FETCHES_LINK_TITLES);
        assert!(!Platform::clipboard_preferences().fetches_link_titles);
        assert_eq!(
            Platform::preference_double(Pref::FETCHES_LINK_TITLES_SINCE, 0.),
            since
        );
        click(cx, "nav-Settings(Sheet)");
        Platform::set_preference_strings(Pref::CLIPBOARD_IGNORED_APPS, &["org.example.App".into()]);
        click(cx, "nav-Settings(Privacy)");
        click(cx, "remove-ignored-org.example.App");
        assert!(
            Platform::clipboard_preferences()
                .clipboard_ignored_apps
                .is_empty()
        );
    }
}
