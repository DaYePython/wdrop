use super::*;
use wdrop_domain::PreferenceKey as Pref;

impl ManagementWindow {
    pub(crate) fn open_text_prompt(
        &mut self,
        title: String,
        subtitle: String,
        initial: String,
        masked: bool,
        secondary: Option<(String, String, String)>,
        on_submit: PromptCallback,
        cx: &mut Context<Self>,
    ) {
        let placeholder_str = if masked {
            String::new()
        } else {
            subtitle.clone()
        };
        let primary_input = cx.new(|cx| {
            let mut input = TextInput::with_placeholder(cx, placeholder_str.into(), masked);
            if !initial.is_empty() {
                input.set_text(&initial, cx);
                input.select_all_text(cx);
            }
            input
        });
        let secondary_state = secondary.map(|(sec_label, sec_hint, sec_init)| {
            let hint_clone = sec_hint.clone();
            let sec_input = cx.new(|cx| {
                let mut input = TextInput::with_placeholder(cx, hint_clone.into(), masked);
                if !sec_init.is_empty() {
                    input.set_text(&sec_init, cx);
                }
                input
            });
            (sec_label, sec_hint, sec_input)
        });
        self.text_prompt = Some(TextPromptModal {
            title,
            subtitle,
            primary_input,
            focus_primary: masked,
            allow_read_only: false,
            secondary: secondary_state,
            on_submit,
        });
        cx.notify();
    }

    pub(super) fn resolve_text_prompt(&mut self, accepted: bool, cx: &mut Context<Self>) {
        let Some(modal) = self.text_prompt.take() else {
            return;
        };
        let submitted = accepted && (self.writable || modal.allow_read_only);
        let mut finish = |input: &Entity<TextInput>| {
            input.update(cx, |input, cx| {
                let value = submitted.then(|| input.text().to_owned());
                input.clear_if_masked(cx);
                value
            })
        };
        let primary = finish(&modal.primary_input);
        let secondary = modal
            .secondary
            .as_ref()
            .and_then(|(_, _, input)| finish(input));
        if let Some(primary) = primary {
            (modal.on_submit)(self, primary, secondary, cx);
        }
        cx.notify();
    }

    pub(super) fn text_prompt_overlay(
        &self,
        dark: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(prompt) = &self.text_prompt else {
            return div().into_any_element();
        };
        let input_box = |entity: Entity<TextInput>| {
            let focused = entity.read(cx).focus_handle().is_focused(window);
            motion::animate(
                ("modal-focus", entity.entity_id()),
                focused as u8 as f32,
                motion::FADE,
                move |amount| {
                    div()
                        .w_full()
                        .h(px(30.))
                        .px(px(9.))
                        .flex()
                        .items_center()
                        .rounded(px(7.))
                        .border_1()
                        .border_color(motion::mix(card_border_color(dark), rgb(0x0a84ff), amount))
                        .bg(rgb(if dark { 0x1e1e20 } else { 0xf7f7f9 }))
                        .child(entity)
                },
            )
        };
        let mut card = div()
            .w(px(420.))
            .max_w_full()
            .flex()
            .flex_col()
            .gap(px(10.))
            .rounded(px(12.))
            .border_1()
            .border_color(card_border_color(dark))
            .bg(if dark { rgb(0x303034) } else { rgb(0xffffff) })
            .p(px(18.))
            .shadow_lg()
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(prompt.title.clone()),
            );
        if !prompt.subtitle.is_empty() {
            card = card.child(
                div()
                    .text_size(px(11.5))
                    .text_color(secondary_text_color(dark))
                    .child(prompt.subtitle.clone()),
            );
        }
        card = card.child(input_box(prompt.primary_input.clone()));
        if let Some((sec_title, sec_help, sec_input)) = &prompt.secondary {
            card = card
                .child(
                    div()
                        .pt(px(4.))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .child(sec_title.clone()),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(secondary_text_color(dark))
                        .child(sec_help.clone()),
                )
                .child(input_box(sec_input.clone()));
        }
        card = card.child(
            div()
                .pt(px(4.))
                .flex()
                .justify_end()
                .gap(px(8.))
                .child(self.action_button(
                    self.t("Cancel"),
                    dark,
                    cx.listener(|this, _, _, cx| this.resolve_text_prompt(false, cx)),
                ))
                .child(self.action_button(
                    self.t("Save"),
                    dark,
                    cx.listener(|this, _, _, cx| this.resolve_text_prompt(true, cx)),
                )),
        );
        modal("text-entry", 420., card)
    }

    pub(super) fn confirmation_overlay(&self, dark: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(confirmation) = &self.confirmation else {
            return div().into_any_element();
        };
        modal("confirmation", 380.,
                div()
                    .w(px(380.))
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(card_border_color(dark))
                    .bg(if dark { rgb(0x303034) } else { rgb(0xffffff) })
                    .p(px(18.))
                    .shadow_lg()
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(confirmation.title.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(secondary_text_color(dark))
                            .child(confirmation.message.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(self.action_button(
                                self.t("Cancel"),
                                dark,
                                cx.listener(|this, _, _, cx| this.resolve_confirmation(false, cx)),
                            ))
                            .when(matches!(&confirmation.action, ConfirmationAction::ReplaceManualCategories(plan) if plan.has_others), |actions| {
                                actions.child(self.action_button(
                                    self.t("Skip Manual Categories"),
                                    dark,
                                    cx.listener(|manager, _, _, cx| {
                                        if let Some(Confirmation { action: ConfirmationAction::ReplaceManualCategories(plan), .. }) = manager.confirmation.take()
                                            && manager.writable && plan.current() {
                                            manager.enqueue_recategorize(plan, false, cx);
                                        }
                                        cx.notify();
                                    }),
                                ))
                            })
                            .child(self.action_button(
                                confirmation.confirm_title.clone(),
                                dark,
                                cx.listener(|this, _, _, cx| this.resolve_confirmation(true, cx)),
                            )),
                    ),
            )
    }
}

fn modal(id: &'static str, width: f32, card: gpui::Div) -> AnyElement {
    motion::enter(id, motion::BADGE, move |amount| {
        let scale = 1. - motion::distance(0.03 * (1. - amount));
        div()
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000088))
            .opacity(amount.clamp(0., 1.))
            .child(card.w(px(width * scale)).p(px(18. * scale)))
    })
    .into_any_element()
}

impl ManagementWindow {
    pub(crate) fn intelligence_sections(
        &self,
        page: SettingsPage,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        intelligence::sections(self, page, dark, cx)
    }

    pub(crate) fn agent_sections(&self, dark: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        agent::sections(self, dark, cx)
    }

    pub(crate) fn t_value(&self, key: &str) -> String {
        self.t(key)
    }
    pub(crate) fn can_write(&self) -> bool {
        self.writable
    }
    pub(crate) fn storage_usage(&self) -> Option<&StorageUsage> {
        self.storage_usage.as_ref()
    }
    pub(crate) fn storage_error(&self) -> Option<&str> {
        self.storage_error.as_deref()
    }
    pub(crate) fn storage_busy(&self) -> bool {
        self.storage_busy
    }
    pub(crate) fn preference_bool(&self, key: &str, fallback: bool) -> bool {
        Platform::preference_bool(key, fallback)
    }
    pub(crate) fn preference_integer(&self, key: &str, fallback: i64) -> i64 {
        Platform::preference_integer(key, fallback)
    }
    pub(crate) fn preference_string(&self, key: &str, fallback: &str) -> String {
        Platform::preference_string(key, fallback)
    }
    pub(crate) fn preference_strings(&self, key: &str) -> Vec<String> {
        if key == wdrop_domain::PreferenceKey::CLIPBOARD_IGNORED_APPS {
            Platform::clipboard_preferences().clipboard_ignored_apps
        } else {
            Platform::preference_strings(key)
        }
    }

    pub(crate) fn set_preference_bool(
        &mut self,
        key: &'static str,
        value: bool,
        cx: &mut Context<Self>,
    ) {
        Platform::set_preference_bool(key, value);
        self.apply_preferences(key, cx);
    }
    pub(crate) fn set_preference_integer(
        &mut self,
        key: &'static str,
        value: i64,
        cx: &mut Context<Self>,
    ) {
        Platform::set_preference_integer(key, value);
        self.apply_preferences(key, cx);
    }
    pub(crate) fn set_preference_string(
        &mut self,
        key: &'static str,
        value: &str,
        cx: &mut Context<Self>,
    ) {
        Platform::set_preference_string(key, value);
        cx.notify();
    }
    pub(crate) fn set_preference_strings(
        &mut self,
        key: &'static str,
        values: &[String],
        cx: &mut Context<Self>,
    ) {
        Platform::set_preference_strings(key, values);
        self.apply_preferences(key, cx);
    }
    fn apply_preferences(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.writable
            && (key.starts_with("clipboard.") || key.starts_with("storage."))
            && let Some(handle) = cx.try_global::<Runtime>().map(|runtime| runtime.0)
        {
            let _ = handle.update(cx, |sheet, _, cx| {
                sheet.apply_preferences(Platform::clipboard_preferences(), cx)
            });
            if matches!(key, "clipboard.fetchesLinkTitles" | "clipboard.ignoredApps") {
                agent::apply_preferences(cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn set_status_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if !self.writable {
            return;
        }
        let changed = cx.try_global::<Runtime>().is_some_and(|runtime| {
            runtime
                .0
                .read_with(cx, |sheet, _| {
                    sheet.status.as_ref().is_some_and(|status| {
                        status.set_visible(visible);
                        status.is_visible() == visible
                    })
                })
                .unwrap_or(false)
        });
        if !changed {
            self.show_notice(self.t("Unavailable"), cx);
        }
        cx.notify();
    }
    pub(crate) fn pending_save_failure(&self, cx: &App) -> bool {
        cx.try_global::<Runtime>().is_some_and(|runtime| {
            runtime
                .0
                .read_with(cx, |sheet, _| sheet.pending_save_failure())
                .unwrap_or(false)
        })
    }
    pub(crate) fn retry_saving(&mut self, cx: &mut Context<Self>) {
        if self.writable
            && let Some(handle) = cx.try_global::<Runtime>().map(|runtime| runtime.0)
        {
            let _ = handle.update(cx, |sheet, _, _| sheet.retry_pending_saves());
        }
        cx.notify();
    }

    pub(super) fn shortcut_labels(cx: &App) -> [String; 3] {
        cx.try_global::<Runtime>()
            .and_then(|runtime| {
                runtime
                    .0
                    .read_with(cx, |sheet, _| {
                        sheet.status.as_ref().map(|s| s.shortcut_labels())
                    })
                    .ok()
                    .flatten()
            })
            .unwrap_or_default()
    }
    pub(crate) fn shortcut_label(&self, index: usize) -> String {
        self.shortcuts[index].clone()
    }
    pub(crate) fn shortcut_is_recording(&self, index: usize) -> bool {
        self.shortcut_recording == Some(index)
    }
    pub(crate) fn shortcut_feedback(&self) -> Option<&str> {
        self.shortcut_feedback.as_deref()
    }
    pub(crate) fn begin_shortcut_recording(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.shortcut_recording = Some(index);
        self.shortcut_feedback = None;
        window.focus(&self.focus);
        cx.notify();
    }
    pub(crate) fn clear_shortcut(&mut self, index: usize, cx: &mut Context<Self>) {
        self.submit_shortcut(index, None, cx);
    }
    pub(super) fn submit_shortcut(
        &mut self,
        index: usize,
        key: Option<&gpui::Keystroke>,
        cx: &mut Context<Self>,
    ) {
        self.shortcut_recording = None;
        let result = Self::change_shortcut(index, key, cx);
        self.shortcut_feedback = result.err();
        self.shortcuts = Self::shortcut_labels(cx);
        cx.notify();
    }
    pub(super) fn change_shortcut(
        index: usize,
        key: Option<&gpui::Keystroke>,
        cx: &App,
    ) -> Result<(), String> {
        cx.try_global::<Runtime>()
            .and_then(|runtime| {
                runtime
                    .0
                    .read_with(cx, |sheet, _| {
                        sheet.status.as_ref().map(|s| s.set_shortcut(index, key))
                    })
                    .ok()
                    .flatten()
            })
            .unwrap_or_else(|| Err("Unavailable".to_owned()))
    }

    pub(crate) fn show_picker(
        &mut self,
        labels: Vec<String>,
        selected: Option<usize>,
        anchor: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_select: impl Fn(&mut Self, usize, &mut Context<Self>) + 'static,
    ) {
        let entries: Vec<_> = labels
            .into_iter()
            .enumerate()
            .map(|(i, title)| MenuEntry::Item(title, i, selected == Some(i)))
            .collect();
        let anchor = Platform::menu_anchor(window, anchor);
        let section = self.section.clone();
        cx.spawn(async move |weak, cx| {
            if let Some(choice) = Platform::popup_picker(entries, selected, anchor).await {
                let _ = weak.update(cx, |m, cx| {
                    if m.section == section && m.confirmation.is_none() {
                        on_select(m, choice, cx);
                    }
                });
            }
        })
        .detach();
    }
    pub(super) fn menu<T: Send + 'static>(
        &mut self,
        entries: Vec<MenuEntry<T>>,
        cx: &mut Context<Self>,
        select: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let section = self.section.clone();
        cx.spawn(async move |weak, cx| {
            if let Some(choice) = Platform::popup(entries).await {
                let _ = weak.update(cx, |m, cx| {
                    if m.section == section && m.confirmation.is_none() {
                        select(m, choice, cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn request_clear_history(
        &mut self,
        since: Option<DateTime<Utc>>,
        title: &str,
        cx: &mut Context<Self>,
    ) {
        if self.writable && !self.storage_busy {
            self.confirmation = Some(Confirmation {
                title: title.to_owned(),
                message: self.t("You can't undo this."),
                confirm_title: self.t("Clear"),
                action: ConfirmationAction::ClearClipboardHistory(since),
            });
            cx.notify();
        }
    }
    pub(crate) fn request_empty_recently_deleted(&mut self, cx: &mut Context<Self>) {
        if self.writable && !self.storage_busy {
            self.confirmation = Some(Confirmation { title: self.t("Empty Recently Deleted?"),
                message: self.t("All items in Recently Deleted will be removed from wdrop. You can't undo this."),
                confirm_title: self.t("Empty"), action: ConfirmationAction::EmptyRecentlyDeleted });
            cx.notify();
        }
    }
    pub(crate) fn run_storage_action(&mut self, action: StorageAction, cx: &mut Context<Self>) {
        if !self.writable || self.storage_busy {
            return;
        }
        if matches!(action, StorageAction::EmptyRecentlyDeleted) {
            self.request_empty_recently_deleted(cx);
            return;
        }
        self.write_storage(action, cx);
    }
    fn write_storage(&mut self, action: StorageAction, cx: &mut Context<Self>) {
        let database = self.database.clone();
        let task = cx.background_spawn(async move {
            DatabaseWriter::open(&database)
                .and_then(|writer| match action {
                    StorageAction::ClearCache => writer.clear_cache(),
                    StorageAction::RemoveIdleShelf => writer.remove_idle_shelf(),
                    StorageAction::EmptyRecentlyDeleted => writer.empty_recently_deleted(),
                })
                .map_err(|error| error.to_string())
        });
        self.finish_storage(task, cx);
    }
    fn finish_storage(
        &mut self,
        result: impl Future<Output = Result<(), String>> + 'static,
        cx: &mut Context<Self>,
    ) {
        self.storage_busy = true;
        self.storage_error = None;
        self.storage_task = None;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let outcome = result.await;
            let _ = weak.update(cx, |this, cx| {
                this.storage_busy = false;
                match outcome {
                    Ok(()) => {
                        this.refresh(cx);
                        this.refresh_storage(cx);
                    }
                    Err(error) => {
                        this.storage_error = Some(error.clone());
                        this.show_notice(error, cx);
                    }
                }
            });
        })
        .detach();
    }
    pub(super) fn refresh_storage(&mut self, cx: &mut Context<Self>) {
        if self.storage_busy {
            return;
        }
        self.storage_error = None;
        let database = self.database.clone();
        self.storage_task = Some(cx.spawn(async move |weak, cx| {
            let result = cx
                .background_spawn(async move {
                    loading::reader(&database).and_then(|reader| reader.storage_usage())
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                match result {
                    Ok(usage) => this.storage_usage = Some(usage),
                    Err(error) => {
                        this.storage_usage = None;
                        this.storage_error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn resolve_confirmation(&mut self, confirmed: bool, cx: &mut Context<Self>) {
        let Some(confirmation) = self.confirmation.take() else {
            return;
        };
        cx.notify();
        if !confirmed {
            if let ConfirmationAction::ClassificationPlan(plan) = &confirmation.action
                && !plan.redo
            {
                Platform::set_preference_bool(Pref::CLASSIFICATION_HAS_OFFERED_BACKFILL, true);
            }
            return;
        }
        if !self.writable {
            return;
        }
        match confirmation.action {
            ConfirmationAction::ChangeStore(change) => self.schedule_change(change, cx),
            ConfirmationAction::ClearClipboardHistory(since) => {
                let receiver = cx
                    .try_global::<Runtime>()
                    .map(|runtime| runtime.0)
                    .and_then(|handle| {
                        handle
                            .update(cx, |sheet, _, cx| sheet.clear_history(since, cx))
                            .ok()
                    });
                let Some(receiver) = receiver else {
                    self.show_notice(self.t("Couldn't Clear History"), cx);
                    return;
                };
                self.finish_storage(
                    async move { receiver.recv().await.map_err(|e| e.to_string())? },
                    cx,
                );
            }
            ConfirmationAction::EmptyRecentlyDeleted => {
                self.write_storage(StorageAction::EmptyRecentlyDeleted, cx)
            }
            ConfirmationAction::DeleteItems(ids) => {
                self.manage(ids, ManagementAction::DeletePermanently, cx)
            }
            ConfirmationAction::DeleteCollection(id) => self.delete_collection(id, cx),
            ConfirmationAction::ReplaceManualCategories(plan) => {
                self.enqueue_recategorize(plan, true, cx)
            }
            ConfirmationAction::DeleteCategory(key) => {
                super::intelligence::delete_category(self, key, cx)
            }
            ConfirmationAction::ClassificationPlan(plan) => {
                super::intelligence::enqueue_classification(self, plan, cx)
            }
            ConfirmationAction::ClearAutomaticCategories => {
                super::intelligence::clear_automatic_categories(self, cx)
            }
        }
    }
}
