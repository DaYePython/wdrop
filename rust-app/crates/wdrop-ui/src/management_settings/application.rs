use super::*;
use wdrop_platform::LoginItemStatus;

impl Form<'_, '_> {
    pub(super) fn general(&self) -> Vec<AnyElement> {
        let status = if CAPABILITIES.login_item.available() {
            Platform::login_item_status()
        } else {
            LoginItemStatus::Unavailable
        };
        let available = status != LoginItemStatus::Unavailable;
        let chinese = self.manager.chinese;
        let enabled = status.is_registered();
        let login = self.action(
            switch("login-item", enabled),
            self.manager.can_write() && available,
            move |manager, _, cx| {
                manager.failed_login_change = Platform::set_login_item_enabled(!enabled)
                    .err()
                    .map(|_| !enabled);
                cx.notify();
            },
        );
        let unavailable = (!available).then(|| self.t("Unavailable"));
        let mut rows = vec![self.labeled("power", "Open at login", unavailable.as_deref(), login)];
        if self
            .manager
            .failed_login_change
            .is_some_and(|requested| requested != enabled)
        {
            rows.push(error_text(
                self.t("Couldn't change this setting. Try again."),
            ));
        }
        if CAPABILITIES.tray.available() {
            let visible = self
                .manager
                .preference_bool("general.statusItemVisible", true);
            rows.push(self.labeled(
                "menubar.rectangle",
                platform::tray_label(chinese),
                None,
                self.action(
                    switch("status-visible", visible),
                    self.manager.can_write(),
                    move |manager, _, cx| {
                        manager.set_status_visible(!visible, cx);
                    },
                ),
            ));
        }
        let approval = (status == LoginItemStatus::RequiresApproval).then(|| {
            let (description, link) = platform::login_approval(chinese);
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(4.))
                .child(self.t(description))
                .child(
                    div()
                        .id("login-items-settings")
                        .text_color(accent(self.dark))
                        .cursor_pointer()
                        .hover(|link| link.underline())
                        .child(self.t(link))
                        .on_click(|_, _, _| Platform::open_login_items_settings()),
                )
                .into_any_element()
        });
        vec![group("", rows, None, approval, self.dark), self.about()]
    }

    fn about(&self) -> AnyElement {
        let info = Platform::app_info;
        let name = info("CFBundleName").unwrap_or_else(|| "wdrop-dev".into());
        let version =
            info("CFBundleShortVersionString").unwrap_or_else(|| env!("CARGO_PKG_VERSION").into());
        let version = match info("CFBundleVersion") {
            Some(build) if build != "0" => self
                .t("Version %@ (%@)")
                .replacen("%@", &version, 1)
                .replace("%@", &build),
            _ => self.t("Version %@").replace("%@", &version),
        };
        let product = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(icons::product_icon().size(px(36.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(secondary_text_color(self.dark))
                            .child(version),
                    ),
            );
        if !CAPABILITIES.updates.available() {
            return self.section("About", vec![product.into_any_element()]);
        }
        self.update_controls(product, self.manager.can_write())
    }

    #[cfg(not(windows))]
    fn update_controls(&self, product: Div, writable: bool) -> AnyElement {
        let updates = Platform::updates();
        #[cfg(target_os = "macos")]
        if !updates.has_feed()
            && let Some(repository) =
                option_env!("WDROP_UPDATE_REPOSITORY").filter(|repository| repository.contains('/'))
        {
            let label = if self.manager.chinese {
                "在 GitHub 检查更新"
            } else {
                "Check for Updates on GitHub"
            };
            let check = self.action(
                button("check-for-updates", label, self.dark),
                writable,
                move |_, _, cx| cx.open_url(&format!("https://github.com/{repository}/releases")),
            );
            return self.section("About", vec![product.child(check).into_any_element()]);
        }
        let check = self.action(
            button("check-for-updates", self.t("Check for Updates"), self.dark),
            writable && updates.can_check(),
            |_, _, cx| {
                Platform::check_for_updates();
                cx.notify();
            },
        );
        let product = product.child(check);
        let enabled = updates.automatic();
        let automatic = self.labeled(
            "arrow.triangle.2.circlepath",
            "Check for updates automatically",
            None,
            self.action(
                switch("auto-updates", enabled),
                writable && updates.started(),
                move |_, _, cx| {
                    if let Err(error) = Platform::updates().set_automatic(!enabled) {
                        eprintln!("Could not change update preferences: {error}");
                    }
                    cx.notify();
                },
            ),
        );
        let chinese = self.manager.chinese;
        let footer = if !updates.has_feed() {
            self.footer(if chinese {
                "开发版未配置更新源，无法手动或自动检查更新。"
            } else {
                "This development build has no update feed. Manual and automatic update checks are unavailable."
            })
        } else if !writable {
            self.footer(if chinese {
                "只读模式下无法检查更新。"
            } else {
                "Update checks are unavailable in read-only mode."
            })
        } else if !updates.started() {
            self.footer(if chinese {
                "无法启动更新程序，请检查更新配置。"
            } else {
                "The updater couldn’t start. Check the update configuration."
            })
        } else if Platform::update_available() {
            self.footer("Update Available")
        } else {
            None
        };
        group(
            &self.t("About"),
            vec![product.into_any_element(), automatic],
            None,
            footer,
            self.dark,
        )
    }

    #[cfg(windows)]
    fn update_controls(&self, product: Div, writable: bool) -> AnyElement {
        use gpui_updater::UpdateStatus;

        let Some(status) = crate::updates::status(self.cx) else {
            let message = match (writable, self.manager.chinese) {
                (false, true) => "只读模式下无法检查更新。",
                (false, false) => "Update checks are unavailable in read-only mode.",
                (true, true) => "此版本未配置更新源。",
                (true, false) => "This build has no update feed.",
            };
            return group(
                &self.t("About"),
                vec![product.into_any_element()],
                None,
                self.footer(message),
                self.dark,
            );
        };
        let automatic = crate::updates::automatic(self.cx);
        let update_available = Platform::update_available();
        let check = self.action(
            button("check-for-updates", self.t("Check for Updates"), self.dark),
            writable && !status.is_busy(),
            |_, _, cx| crate::updates::check_manually(cx),
        );
        let automatic_control = self.action(
            switch("auto-updates", automatic),
            writable,
            move |_, _, cx| crate::updates::set_automatic(cx, !automatic),
        );
        let mut rows = vec![product.child(check).into_any_element()];
        rows.push(self.labeled(
            "arrow.triangle.2.circlepath",
            "Check for updates automatically",
            None,
            automatic_control,
        ));

        let status_text = match &status {
            UpdateStatus::Checking => Some(self.t("Checking for updates…")),
            UpdateStatus::UpToDate => Some(self.t("wdrop is up to date.")),
            UpdateStatus::Downloading { .. } => Some(self.t("Downloading update…")),
            UpdateStatus::Installing => Some(self.t("Installing update…")),
            UpdateStatus::Errored(error) => Some(error.to_string()),
            UpdateStatus::Available(version) if update_available => {
                Some(format!("{}  {version}", self.t("Update Available")))
            }
            _ => None,
        };
        if let Some(message) = status_text {
            rows.push(
                div()
                    .text_size(px(12.))
                    .text_color(secondary_text_color(self.dark))
                    .child(message)
                    .into_any_element(),
            );
        }

        if crate::updates::prompt_open(self.cx) && update_available {
            let install = self.action(
                button("install-update", self.t("Install Update"), self.dark),
                writable,
                |_, _, cx| crate::updates::install(cx),
            );
            let later = self.action(
                button("remind-later", self.t("Remind Me Later"), self.dark),
                true,
                |_, _, cx| crate::updates::remind_later(cx),
            );
            let skip = self.action(
                button("skip-update", self.t("Skip This Version"), self.dark),
                true,
                |_, _, cx| crate::updates::skip(cx),
            );
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(6.))
                    .children([
                        skip.into_any_element(),
                        later.into_any_element(),
                        install.into_any_element(),
                    ])
                    .into_any_element(),
            );
        }

        group(&self.t("About"), rows, None, None, self.dark)
    }

    pub(super) fn sheet(&self) -> Vec<AnyElement> {
        let mut sections = Vec::new();
        if CAPABILITIES.global_shortcuts.available() {
            let shortcuts = [
                ("menubar.dock.rectangle", "Open Sheet"),
                ("tray", "Open Shelf"),
                ("archivebox", "Open Library"),
            ]
            .into_iter()
            .enumerate()
            .map(|(index, (icon, key))| self.labeled(icon, key, None, self.shortcut(index)))
            .collect();
            let feedback = self
                .manager
                .shortcut_feedback()
                .map(|message| error_text(self.shortcut_message(message)));
            sections.push(group(
                &self.t("Keyboard Shortcuts"),
                shortcuts,
                None,
                feedback,
                self.dark,
            ));
        }
        let mut behavior = vec![
            self.labeled("macwindow", "Open to", None, self.open_to()),
            self.labeled(
                "arrow.up.left.and.arrow.down.right",
                "Card size",
                None,
                self.card_sizes(),
            ),
        ];
        if CAPABILITIES.drag_drop.available() {
            behavior.push(self.toggle(
                "cursorarrow.motionlines",
                "Shake to drop",
                Some("Shake the mouse while dragging files to stash or pin them."),
                Pref::SHEET_SHAKE_TO_DROP_ENABLED,
                true,
            ));
        }
        sections.push(self.section("Behavior & Appearance", behavior));
        if CAPABILITIES.drag_drop.available() {
            sections.push(self.section(
                "When Closing",
                vec![
                    self.toggle(
                        "arrow.up.forward.square",
                        "Close the Sheet after dragging an item out",
                        None,
                        Pref::SHEET_HIDES_AFTER_DRAG,
                        true,
                    ),
                    self.toggle(
                        "cursorarrow.motionlines",
                        "Close the Sheet after dropping, when it was opened by shaking",
                        None,
                        Pref::SHEET_HIDES_AFTER_SHAKE_DROP,
                        true,
                    ),
                ],
            ));
        }
        sections
    }

    fn shortcut_message(&self, message: &str) -> String {
        let localized = self.t(message);
        if !self.manager.chinese || localized != message {
            return localized;
        }
        match message {
            "This shortcut is already in use. Choose another." => "此快捷键已被占用，请换一个。",
            "This shortcut is already assigned to another action" => "此快捷键已分配给其他操作。",
            "This shortcut is already used by an application menu item" => {
                "此快捷键已被 App 菜单占用。"
            }
            "This shortcut is already used by a macOS system shortcut" => {
                "此快捷键已被 macOS 系统占用。"
            }
            "The Fn modifier is not supported for global shortcuts" => {
                "全局快捷键不支持 Fn 修饰键。"
            }
            "A global shortcut needs a modifier or a function key" => {
                "请搭配修饰键，或使用功能键。"
            }
            "Shift alone is not supported for global shortcuts" => {
                "全局快捷键不能只用 Shift 作为修饰键。"
            }
            "Global shortcut registration is unavailable" => "无法注册全局快捷键。",
            _ => "无法设置此快捷键，请换一个重试。",
        }
        .to_owned()
    }

    fn shortcut(&self, index: usize) -> Div {
        let label = self.manager.shortcut_label(index);
        let recording = self.manager.shortcut_is_recording(index);
        let placeholder = match (recording, self.manager.chinese) {
            (true, true) => "请按快捷键…",
            (true, false) => "Press keys…",
            (false, true) => "录制快捷键",
            (false, false) => "Record Shortcut",
        };
        let has_shortcut = !label.is_empty();
        let text = if recording || !has_shortcut {
            placeholder.to_owned()
        } else {
            label
        };
        let record = button(("record-shortcut", index), text, self.dark)
            .min_w(px(132.))
            .when(has_shortcut && !recording, |control| control.px(px(24.)))
            .when(recording, |control| {
                control.border(px(1.5)).border_color(accent(self.dark))
            })
            .when(!recording && !has_shortcut, |control| {
                control.text_color(secondary_text_color(self.dark))
            });
        div()
            .relative()
            .flex()
            .items_center()
            .child(self.action(
                record,
                self.manager.can_write(),
                move |manager, window, cx| {
                    manager.begin_shortcut_recording(index, window, cx);
                },
            ))
            .when(has_shortcut && !recording, |controls| {
                let clear = div()
                    .id(("clear-shortcut", index))
                    .debug_selector(|| format!("clear-shortcut-{index}"))
                    .absolute()
                    .right(px(2.))
                    .top(px(2.))
                    .occlude()
                    .size(px(19.))
                    .rounded_full()
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|el| el.bg(rgba(0x88888825)))
                    .tooltip(controls::help(self.t("Clear"), self.dark))
                    .child(symbol(
                        "xmark.circle.fill",
                        if self.dark { 0xbcbcc0 } else { 0x84848a },
                        13.,
                    ));
                controls.child(self.action(
                    clear,
                    self.manager.can_write(),
                    move |manager, _, cx| {
                        manager.clear_shortcut(index, cx);
                        cx.stop_propagation();
                    },
                ))
            })
    }

    fn open_to(&self) -> Div {
        let last = self
            .manager
            .preference_string(Pref::SHEET_DEFAULT_TAB, "clipboard")
            == "lastUsed";
        let mut tabs = div()
            .flex()
            .flex_shrink_0()
            .p(px(2.))
            .rounded(px(7.))
            .bg(tab_track_color(self.dark));
        for (key, title, selected) in [
            ("clipboard", "Clipboard", !last),
            ("lastUsed", "Last Used Tab", last),
        ] {
            let tab = div()
                .id(key)
                .debug_selector(|| key.into())
                .px(px(10.))
                .h(px(21.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(12.))
                .rounded(px(5.))
                .when(selected, |tab| {
                    tab.bg(selected_tab_color(self.dark)).shadow_sm()
                })
                .when(!selected, |tab| {
                    tab.hover(|style| style.bg(rgba(0x88888820)))
                })
                .child(self.t(title));
            tabs = tabs.child(
                self.action(tab, self.manager.can_write(), move |manager, _, cx| {
                    manager.set_preference_string(Pref::SHEET_DEFAULT_TAB, key, cx);
                }),
            );
        }
        tabs
    }

    fn card_sizes(&self) -> Div {
        let selected = Platform::sheet_card_size();
        let mut sizes = div().flex().flex_shrink_0().gap(px(4.));
        for (size, key, width) in [
            (SheetCardSize::Small, "small", 20.),
            (SheetCardSize::Medium, "medium", 25.),
            (SheetCardSize::Large, "large", 30.),
        ] {
            let active = size == selected;
            let ink = if active {
                accent(self.dark)
            } else {
                gpui::Rgba {
                    a: 0.7,
                    ..secondary_text_color(self.dark)
                }
            };
            let glyph = div()
                .w(px(width))
                .h(px((width * 1.15).round()))
                .overflow_hidden()
                .rounded(px(4.))
                .border(px(1.5))
                .border_color(ink)
                .child(div().h(px(4.5)).bg(ink));
            let choice = div()
                .id(key)
                .debug_selector(|| key.into())
                .w(px(52.))
                .h(px(67.))
                .pb(px(5.))
                .rounded(px(8.))
                .flex()
                .flex_col()
                .items_center()
                .justify_end()
                .gap(px(5.))
                .cursor_pointer()
                .text_size(px(11.))
                .line_height(px(14.))
                .when(active, |choice| {
                    choice
                        .bg(accent_fill(self.dark))
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!active, |choice| {
                    choice
                        .text_color(secondary_text_color(self.dark))
                        .hover(|style| style.bg(rgba(0x88888816)))
                })
                .child(glyph)
                .child(self.t(&format!("cardSize.{key}")));
            sizes = sizes.child(self.action(
                choice,
                self.manager.can_write(),
                move |manager, _, cx| {
                    manager.set_preference_string(Pref::SHEET_CARD_SIZE, key, cx);
                },
            ));
        }
        sizes
    }
}
