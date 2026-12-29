use super::*;
use chrono::Utc;
use wdrop_platform::GuidedPermission::{self, Accessibility, FullDiskAccess};

impl Form<'_, '_> {
    pub(super) fn privacy(&self) -> Vec<AnyElement> {
        let sensitive = self.picker(
            "eye.slash",
            "Delete sensitive content after",
            None,
            Pref::CLIPBOARD_SENSITIVE_RETENTION_HOURS,
            24,
            &[
                (1, "1 Hour"),
                (24, "24 Hours"),
                (168, "7 Days"),
                (0, "Never"),
            ],
        );
        let mut sections = Vec::new();
        if CAPABILITIES.permission_guide.available() {
            sections.push(self.permissions());
        }
        if crate::management::recognition_unavailable(self.cx) {
            let (title, message, retry) = if self.manager.chinese {
                (
                    "图片文字识别",
                    "本地识别不可用。安装识别引擎和语言包后可重试。",
                    "重试",
                )
            } else {
                (
                    "Image text recognition",
                    "Local recognition is unavailable. Install an OCR engine and language pack, then try again.",
                    "Retry",
                )
            };
            let action = self.action(
                button("retry-local-ocr", retry.to_owned(), self.dark),
                self.manager.can_write(),
                |_, _, cx| {
                    crate::management::retry_recognition(cx);
                    cx.notify();
                },
            );
            sections.push(section(
                title,
                vec![row(title, Some(message), action, self.dark)],
                self.dark,
            ));
        }
        sections.extend([
            group(&self.t("Sensitive Content"), vec![sensitive], None,
                self.footer("Bank card numbers, API keys, tokens and private keys are hidden until you point at or select them, and are never sent for categorization. Right-click an item to change this."), self.dark),
            self.ignored_apps(),
            self.network(),
        ]);
        sections
    }

    fn permissions(&self) -> AnyElement {
        let open_settings = |id: &'static str, permission| {
            self.action(
                button(id, self.t("Open System Settings"), self.dark),
                self.manager.can_write(),
                move |manager, _, cx| manager.permission_settings(permission, cx),
            )
            .into_any_element()
        };
        let trusted = Platform::accessibility_is_trusted();
        let control = if trusted {
            let green = if self.dark { 0x46cd67 } else { 0x208539 };
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .rounded_full()
                .px(px(8.))
                .py(px(3.))
                .bg(rgba(0x34c7591f))
                .text_color(rgb(green))
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .child(symbol("checkmark.circle.fill", green, 13.))
                .child(self.t("Allowed"))
                .into_any_element()
        } else {
            open_settings("open-accessibility", Accessibility)
        };
        let permission = self.labeled(
            "accessibility",
            Accessibility.title(),
            Some(&self.t(if trusted {
                "Lets wdrop paste into the app you're using when you press Return in the Sheet."
            } else {
                "Turn this on to paste with Return. Otherwise, press Return to copy and ⌘V to paste."
            })),
            control,
        );
        let disk = self.labeled(
            "externaldrive",
            FullDiskAccess.title(),
            Some(&self.t(GuidedPermission::DISK_DESCRIPTION)),
            open_settings("open-full-disk-access", FullDiskAccess),
        );
        group(
            &self.t("Permissions"),
            vec![permission, disk],
            None,
            None,
            self.dark,
        )
    }

    fn ignored_apps(&self) -> AnyElement {
        let add = self.action(
            button("add-ignored-app", self.t("Add App"), self.dark),
            self.manager.can_write(),
            |manager, _, cx| {
                if !CAPABILITIES.native_dialogs.available() {
                    let title = manager.t("Add App");
                    let hint = if manager.chinese {
                        "输入程序文件名或路径（例如 1Password.exe 或 KeePass.exe）".to_owned()
                    } else {
                        "Enter executable name or path (e.g. 1Password.exe or KeePass.exe)"
                            .to_owned()
                    };
                    manager.open_text_prompt(
                        crate::text_prompt::Form {
                            title,
                            message: hint,
                            primary: crate::text_prompt::Field::text(
                                manager.t("Name"),
                                String::new(),
                            ),
                            secondary: None,
                            confirm: manager.t("Save"),
                        },
                        Box::new(|manager, raw, _, cx| {
                            let val = raw.trim().to_owned();
                            if val.is_empty() {
                                return;
                            }
                            let mut apps = manager.preference_strings(Pref::CLIPBOARD_IGNORED_APPS);
                            if !apps.iter().any(|a| a.eq_ignore_ascii_case(&val)) {
                                apps.push(val);
                                manager.set_preference_strings(
                                    Pref::CLIPBOARD_IGNORED_APPS,
                                    &apps,
                                    cx,
                                );
                            }
                        }),
                        cx,
                    );
                    return;
                }
                let chinese = manager.chinese;
                cx.spawn(async move |weak, cx| {
                    let picked = Platform::choose_apps(chinese).await;
                    if picked.is_empty() {
                        return;
                    }
                    let _ = weak.update(cx, |manager, cx| {
                        let mut apps = manager.preference_strings(Pref::CLIPBOARD_IGNORED_APPS);
                        let before = apps.len();
                        for id in picked {
                            if !apps.contains(&id) {
                                apps.push(id);
                            }
                        }
                        if apps.len() != before {
                            manager.set_preference_strings(Pref::CLIPBOARD_IGNORED_APPS, &apps, cx);
                        }
                    });
                })
                .detach();
            },
        );
        let mut rows: Vec<_> = self
            .manager
            .preference_strings(Pref::CLIPBOARD_IGNORED_APPS)
            .into_iter()
            .map(|id| self.ignored_app(id))
            .collect();
        if rows.is_empty() {
            rows.push(
                div()
                    .w_full()
                    .text_center()
                    .text_size(px(12.5))
                    .text_color(secondary_text_color(self.dark))
                    .child(self.t("No ignored apps yet"))
                    .into_any_element(),
            );
        }
        group(
            &self.t("Ignored Apps"),
            rows,
            Some(add.into_any_element()),
            self.footer("wdrop doesn't record anything you copy in these apps."),
            self.dark,
        )
    }

    fn ignored_app(&self, id: String) -> AnyElement {
        let remove = div()
            .id("remove")
            .debug_selector(|| format!("remove-ignored-{id}"))
            .tooltip(controls::help(self.t("Remove"), self.dark))
            .size(px(22.))
            .rounded_full()
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .hover(|el| el.bg(rgba(0xff453a1c)))
            .child(symbol(
                "minus.circle",
                if self.dark { 0xff6961 } else { 0xd42d24 },
                16.,
            ));
        div()
            .id(ElementId::Name(format!("ignore-{id}").into()))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(icons::IgnoredApp {
                bundle_id: id.clone(),
                dark: self.dark,
            })
            .child(
                self.action(remove, self.manager.can_write(), move |manager, _, cx| {
                    let mut apps = manager.preference_strings(Pref::CLIPBOARD_IGNORED_APPS);
                    apps.retain(|bundle| *bundle != id);
                    manager.set_preference_strings(Pref::CLIPBOARD_IGNORED_APPS, &apps, cx);
                }),
            )
            .into_any_element()
    }

    fn network(&self) -> AnyElement {
        let enabled = self
            .manager
            .preference_bool(Pref::FETCHES_LINK_TITLES, false);
        let fetch = self.action(
            switch(Pref::FETCHES_LINK_TITLES, enabled),
            self.manager.can_write(),
            move |manager, _, cx| {
                // Persist the boundary before the boolean setter reconfigures the live service.
                if !enabled {
                    Platform::set_preference_double(
                        Pref::FETCHES_LINK_TITLES_SINCE,
                        Utc::now().timestamp() as f64,
                    );
                }
                manager.set_preference_bool(Pref::FETCHES_LINK_TITLES, !enabled, cx);
            },
        );
        let details = div().flex().flex_col().gap(px(4.))
            .child(self.t("wdrop visits each new link to read its page title and site icon. Some one-time links, such as sign-in links, may stop working after they're visited. Sensitive links aren't visited."))
            .child(self.t("Apart from this, wdrop only connects to the internet to check for updates, for Smart Categories after you turn them on, and when you start Suggest Categories."));
        group(
            &self.t("Network"),
            vec![self.labeled("link", "Fetch titles and icons for links", None, fetch)],
            None,
            Some(details.into_any_element()),
            self.dark,
        )
    }
}
