use super::*;
use cards::Card;
use gpui::{
    AnyElement, ClickEvent, ElementInputHandler, FontWeight, MouseButton, PromptButton,
    PromptLevel, WindowAppearance, canvas, div, rgb, rgba,
};
use menus::Menu;
use motion::Feedback;
pub(super) use wdrop_platform::PromptFocus;

impl Render for SheetWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let focused = self.search_input.read(cx).focus_handle().is_focused(window);
        let root = div()
            .size_full()
            .overflow_hidden()
            .pt(px(16.))
            .px(px(12.))
            .text_color(primary_text_color(dark));
        if !self.shown && !self.motion.exiting() {
            return root;
        }
        if self.shown {
            self.follow_preview(window, cx);
        }
        let (offset, opacity) = self.presentation(window, cx);
        let mode = motion::changed(window, cx, "drop-mode", self.drop_session.is_some(), false);
        let root = root.opacity(opacity).when(offset < 0., |root| {
            root.child(
                div()
                    .absolute()
                    .bottom_0()
                    .left(px(12.))
                    .right(px(12.))
                    .h(px(-offset))
                    .bg(sheet_surface_color(dark)),
            )
        });
        let panel = div()
            .relative()
            .top(px(offset))
            .flex()
            .flex_col()
            .size_full()
            .rounded_tl(px(24.))
            .rounded_tr(px(24.))
            .bg(sheet_surface_color(dark))
            .shadow_lg()
            .pt(px(14.))
            .px(px(16.));
        if let Some(session) = &self.drop_session {
            return root.child(panel.child(self.drop_view(session, dark, window).opacity(mode)));
        }
        root.child(
            panel
                .opacity(mode)
                .track_focus(&self.focus_handle)
                .on_key_down(cx.listener(Self::on_key_down))
                .capture_any_mouse_down(cx.listener(|sheet, _, _, _| sheet.drag.pressed = None))
                .on_mouse_move(cx.listener(Self::drag_card))
                .on_mouse_up(MouseButton::Left, cx.listener(Self::release_card))
                .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release_card))
                .on_modifiers_changed(cx.listener(
                    |this, event: &gpui::ModifiersChangedEvent, _, cx| {
                        this.command_held = event.modifiers.platform;
                        cx.notify();
                    },
                ))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        window.focus(&this.focus_handle);
                        cx.notify();
                    }),
                )
                .child(self.top_bar(focused, dark, window, cx))
                .child(self.card_strip(dark, window, cx))
                .children(self.popup_element(dark, cx))
                .children(self.collection_prompt_overlay(dark, window, cx))
                .when(!self.shown, |panel| {
                    panel.child(div().absolute().inset_0().occlude())
                }),
        )
    }
}

impl SheetWindow {
    pub(super) fn prompt_retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.save_prompt_open || !self.pending_save_failure() {
            return;
        }
        self.save_prompt_open = true;
        let focus = if self.native {
            PromptFocus::capture(window)
        } else {
            None
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            self.t("Can't Save · Recording Paused"),
            Some(self.t(
                "Pending items are kept. Free up disk space or reconnect the storage, then retry.",
            )),
            &[
                PromptButton::ok(self.t("Retry Saving")),
                PromptButton::cancel(self.t("Cancel")),
            ],
            cx,
        );
        cx.spawn_in(window, async move |weak, cx| {
            let retry = matches!(answer.await, Ok(0));
            let switched = match focus {
                Some(focus) => !focus.restore().await,
                None => false,
            };
            let _ = weak.update_in(cx, |sheet, window, cx| {
                sheet.save_prompt_open = false;
                if switched {
                    sheet.hide(window, cx);
                }
                if retry {
                    sheet.retry_pending_saves();
                }
            });
        })
        .detach();
    }

    fn search_control(
        &self,
        focused: bool,
        progress: f32,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let expanded = focused || !self.query.is_empty();
        let tint = if expanded {
            secondary_text_color(dark)
        } else {
            primary_text_color(dark)
        };
        let input = self.search_input.clone();
        let focus = self.focus_handle.clone();
        let fallback = self.shown && self.popup.is_none();
        let icon = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                // Register the same IME target while the panel itself owns focus.
                // AppKit can deliver its first marked string before a new frame is painted.
                if fallback {
                    window.handle_input(&focus, ElementInputHandler::new(bounds, input), cx);
                }
            },
        )
        .absolute()
        .inset_0();
        let icon = tinted_symbol("magnifyingglass", tint, 16.)
            .relative()
            .child(icon);
        div()
            .id("search")
            .debug_selector(|| "search".into())
            .flex()
            .items_center()
            .min_w_0()
            .h(px(30.))
            .w(px(30. + 250. * progress.max(0.)))
            .rounded_full()
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.focus_search(window, cx);
                }),
            )
            .when(expanded || progress > 0., |d| {
                d.px(px(6. + 4. * progress))
                    .gap(px(6. * progress))
                    .border_1()
                    .border_color(motion::mix(
                        rgba(0),
                        if focused {
                            rgba(0x0a84ff99)
                        } else {
                            card_border_color(dark)
                        },
                        progress,
                    ))
                    .bg(motion::mix(
                        rgba(0),
                        if dark {
                            rgba(0xffffff29)
                        } else {
                            rgb(0xffffff)
                        },
                        progress,
                    ))
            })
            .when(!expanded && progress == 0., |d| {
                d.justify_center().feedback(tab_track_color(dark), 15.)
            })
            .child(icon)
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .text_size(px(13.))
                    .opacity(progress.clamp(0., 1.))
                    .when(expanded, |d| d.flex_1())
                    .when(!expanded, |d| d.w(px(0.)))
                    .child(self.search_input.clone()),
            )
            .when(!self.query.is_empty(), |d| {
                let clear = div()
                    .id("clear-query")
                    .debug_selector(|| "clear-query".into())
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .size(px(15.))
                    .child(tinted_symbol(
                        "xmark.circle.fill",
                        secondary_text_color(dark),
                        15.,
                    ))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.search_input
                            .update(cx, |input, cx| input.set_text("", cx));
                        this.focus_search(window, cx);
                    }));
                d.child(motion::enter(
                    "clear-query-in",
                    motion::HOVER,
                    move |amount| clear.opacity(amount),
                ))
            })
    }

    fn top_bar(
        &self,
        focused: bool,
        dark: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let search = motion::value(
            window,
            cx,
            "search-expansion",
            (focused || !self.query.is_empty()) as u8 as f32,
            motion::SEARCH,
        );
        let center_progress = motion::changed(
            window,
            cx,
            "selection-bar",
            self.selection.ordered.len() > 1,
            false,
        );
        let notice = motion::notice(window, cx, self.notice.as_deref());
        let paused = motion::presence(
            window,
            cx,
            "recording-paused",
            self.paused.then(|| self.pending_save_failure()),
            motion::SNAPPY,
        );
        let center = if self.selection.ordered.len() > 1 {
            self.multiple(dark, cx)
        } else {
            self.tabs(dark, cx)
        };
        div()
            .flex()
            .w_full()
            .h(px(30.))
            .flex_shrink_0()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .items_center()
                    .child(self.search_control(focused, search, dark, cx))
                    .when_some(paused, |bar, (failure, amount)| {
                        let (id, icon, title) = if failure {
                            (
                                "save-failure",
                                "exclamationmark.triangle.fill",
                                "Can't Save · Recording Paused",
                            )
                        } else {
                            (
                                "resume-recording",
                                "pause.fill",
                                "Recording Paused · Resume",
                            )
                        };
                        let tint = if dark { rgb(0xff9f0a) } else { rgb(0xff9500) };
                        bar.child(
                            div()
                                .id(id)
                                .opacity(amount)
                                .overflow_hidden()
                                .max_w(px(240. * amount))
                                .debug_selector(move || id.into())
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .h(px(24.))
                                .px(px(10.))
                                .ml(px(8.))
                                .min_w_0()
                                .rounded_full()
                                .bg(rgba(0xff950029))
                                .text_color(tint)
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .child(tinted_symbol(icon, tint, 12.))
                                .child(div().min_w_0().truncate().child(self.t(title)))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if !this.paused {
                                        return;
                                    }
                                    if this.pending_save_failure() {
                                        this.prompt_retry(window, cx);
                                    } else {
                                        this.resume(cx);
                                    }
                                })),
                        )
                    })
                    .when_some(notice, |bar, (text, opacity)| {
                        bar.child(
                            div()
                                .opacity(opacity)
                                .ml(px(8.))
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .child(text),
                        )
                    }),
            )
            .child(
                center
                    .relative()
                    .top(px(motion::distance(3. * (1. - center_progress))))
                    .opacity(center_progress),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .justify_end()
                    .items_center()
                    .child(self.filters(dark, cx))
                    .child(
                        div()
                            .id("sheet-more")
                            .debug_selector(|| "sheet-more".into())
                            .relative()
                            .size(px(30.))
                            .flex_shrink_0()
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .feedback(tab_track_color(dark), 15.)
                            .child(tinted_symbol("ellipsis", primary_text_color(dark), 16.))
                            .when(self.writable && Platform::update_available(), |button| {
                                button.child(
                                    div()
                                        .absolute()
                                        .top(px(3.))
                                        .right(px(2.))
                                        .size(px(7.))
                                        .rounded_full()
                                        .bg(rgb(0xff3b30)),
                                )
                            })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.more_menu(window, cx)),
                            ),
                    ),
            )
    }

    fn tabs(&self, dark: bool, cx: &mut Context<Self>) -> gpui::Div {
        let pill = motion::Pill::default();
        let mut track = div()
            .debug_selector(|| "sheet-tabs".into())
            .relative()
            .child(pill.background(selected_tab_color(dark), motion::NAVIGATION))
            .flex()
            .p(px(2.))
            .gap(px(2.))
            .rounded_full()
            .bg(tab_track_color(dark))
            .h(px(30.));
        for (zone, key) in [
            (Zone::Clipboard, "Clipboard"),
            (Zone::Shelf, "Shelf"),
            (Zone::Library, "Library"),
        ] {
            let selected = self.browse.scope.zone() == zone;
            let library = zone == Zone::Library;
            let title = if library {
                self.library_title()
            } else {
                self.t(key)
            };
            let button = div()
                .id(key)
                .debug_selector(|| key.into())
                .flex()
                .h_full()
                .items_center()
                .justify_center()
                .pl(px(16.))
                .pr(px(if library { 4. } else { 16. }))
                .min_w(px(if library { 44. } else { 68. }))
                .cursor_pointer()
                .child(
                    div()
                        .max_w(px(160.))
                        .truncate()
                        .child(motion::Label(title.to_owned())),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.browse.scope.zone() != zone {
                        this.choose(Choice::View(zone.into()), cx);
                    }
                }));
            let segment = div()
                .relative()
                .flex()
                .items_center()
                .h(px(26.))
                .text_size(px(13.))
                .rounded_full()
                .when(selected, |d| {
                    d.child(pill.anchor()).font_weight(FontWeight::SEMIBOLD)
                })
                .when(!selected, |d| {
                    d.font_weight(FontWeight::MEDIUM)
                        .hover(|d| d.bg(tab_track_color(dark)))
                })
                .child(button)
                .when(library, |d| {
                    d.child(
                        div()
                            .id("library-menu")
                            .debug_selector(|| "library-menu".into())
                            .mr(px(2.))
                            .flex()
                            .size(px(22.))
                            .rounded_full()
                            .feedback(tab_track_color(dark), 11.)
                            .cursor_pointer()
                            .items_center()
                            .justify_center()
                            .text_color(secondary_text_color(dark))
                            .child(control_symbol("chevron.down", 9, SymbolWeight::Bold))
                            .on_click(cx.listener(|this, ev, window, cx| {
                                this.toggle_menu(Menu::Library, ev, window, cx)
                            })),
                    )
                });
            track = track.child(segment);
        }
        track
    }

    fn multiple(&self, dark: bool, cx: &mut Context<Self>) -> gpui::Div {
        let count = self.selection.ordered.len();
        let deleted = self.browse.scope == Scope::RecentlyDeleted;
        let can_pin = self.writable && !deleted && self.browse.scope.zone() != Zone::Library;
        let buttons = [
            ("selection-paste", "Paste", !deleted),
            ("selection-pin", "Pin", can_pin),
            ("selection-restore", "Restore", self.writable && deleted),
            (
                "selection-delete",
                if deleted {
                    "Delete Permanently"
                } else {
                    "Delete"
                },
                self.writable,
            ),
        ];
        let title = self
            .t("^[%lld item](inflect: true) selected")
            .replace("^[%lld item](inflect: true)", "%lld items")
            .replace("%lld", &count.to_string());
        div()
            .flex()
            .items_center()
            .p(px(2.))
            .gap(px(2.))
            .rounded_full()
            .bg(tab_track_color(dark))
            .h(px(30.))
            .child(
                div()
                    .flex()
                    .px(px(10.))
                    .h_full()
                    .rounded_full()
                    .items_center()
                    .bg(selected_tab_color(dark))
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .gap(px(5.))
                    .child(symbol("checkmark.circle.fill", 0x0a84ff, 13.))
                    .child(title),
            )
            .children(buttons.into_iter().filter(|b| b.2).map(|(id, key, _)| {
                div()
                    .id(id)
                    .debug_selector(move || id.into())
                    .flex()
                    .items_center()
                    .px(px(8.))
                    .h_full()
                    .rounded_full()
                    .cursor_pointer()
                    .feedback(tab_track_color(dark), 13.)
                    .text_size(px(12.))
                    .when(id == "selection-delete", |el| el.text_color(rgb(0xff453a)))
                    .child(self.t(key))
                    .on_click(cx.listener(move |s, _, window, cx| {
                        use wdrop_persistence::ManagementAction;
                        match id {
                            "selection-paste" => s.export_selection(None, true, false, window, cx),
                            "selection-pin" => s.change_cards(ManagementAction::Pin, window, cx),
                            "selection-restore" => {
                                s.change_cards(ManagementAction::Restore, window, cx)
                            }
                            _ => s.delete_cards(window, cx),
                        }
                    }))
            }))
            .child(
                div()
                    .id("clear-selection")
                    .debug_selector(|| "clear-selection".into())
                    .flex()
                    .size(px(26.))
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .feedback(tab_track_color(dark), 13.)
                    .child(tinted_symbol("xmark", secondary_text_color(dark), 11.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(current) = this.selection.current() {
                            this.selection.select(current);
                        }
                        cx.notify();
                    })),
            )
    }

    pub(super) fn reveal_selection(&mut self) {
        self.motion.scroll = None;
        if let Some(index) = self.selection.current() {
            self.scroll.scroll_to_item(index);
        }
    }

    fn click_card(
        &mut self,
        id: i64,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.loading || self.drag.suppress_click {
            self.drag.suppress_click = false;
            return;
        }
        let Some(index) = self.items().iter().position(|item| item.row_id == id) else {
            return;
        };
        self.stack_task = None;
        window.focus(&self.focus_handle);
        let modifiers = event.modifiers();
        if !modifiers.platform
            && !modifiers.shift
            && self.expanded.is_none()
            && self.items()[index].is_stack
            && self.browse.scope != Scope::RecentlyDeleted
        {
            self.expand(id, cx);
        } else {
            self.selection
                .click(index, modifiers.platform, modifiers.shift);
            self.scroll_to_selection(cx);
            if event.click_count() == 2 && !modifiers.platform && !modifiers.shift {
                if self.items()[index].kind == "image" && self.items()[index].id.is_none() {
                    self.quick_look = Some(Default::default());
                } else {
                    self.export_selection(Some(index), true, false, window, cx);
                }
            }
        }
        cx.notify();
    }

    fn card_actions(&self, index: usize, dark: bool, cx: &mut Context<Self>) -> gpui::Div {
        use wdrop_persistence::ManagementAction;

        let item = &self.items()[index];
        let id = item.row_id;
        let deleted = self.browse.scope == Scope::RecentlyDeleted;
        let multiple = self.selection.ordered.len() > 1 && self.selection.ordered.contains(&index);
        let relocate =
            !deleted && !multiple && item.id.is_some_and(|id| self.missing_files.contains(&id));
        let button = |key: &'static str, title: &'static str, icon: &'static str| {
            div()
                .id(key)
                .debug_selector(move || key.into())
                .flex()
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded_full()
                .cursor_pointer()
                .feedback(rgba(if dark { 0xffffff1a } else { 0x0000000f }), 12.)
                .tooltip(management_settings::controls::help(
                    self.t(title).to_owned(),
                    dark,
                ))
                .child(
                    sized_symbol(
                        icon,
                        primary_text_color(dark),
                        13.,
                        11.5,
                        SymbolWeight::Semibold,
                    )
                    // Align the pin's cap with the ellipsis in the 24 pt button.
                    .when(icon == "pin", |image| image.relative().top(px(-1.5))),
                )
        };
        let mut bar = div()
            .absolute()
            .top(px(cards::HEADER + 6.))
            .right(px(6.))
            .flex()
            .gap(px(2.))
            .p(px(2.))
            .rounded_full()
            .bg(rgba(if dark { 0x3d3d3df0 } else { 0xf7f7f7f0 }))
            .shadow(vec![gpui::BoxShadow {
                color: rgba(0x00000026).into(),
                offset: point(px(0.), px(1.)),
                blur_radius: px(3.),
                spread_radius: px(0.),
            }]);
        if self.writable && relocate {
            bar = bar.child(
                div()
                    .id("card-relocate")
                    .debug_selector(|| "card-relocate".into())
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .h(px(24.))
                    .px(px(8.))
                    .rounded_full()
                    .bg(rgb(if dark { 0xff453a } else { 0xff3b30 }))
                    .text_color(rgb(0xffffff))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .child(sized_symbol(
                        "folder.badge.questionmark",
                        rgb(0xffffff),
                        17.,
                        11.,
                        SymbolWeight::Semibold,
                    ))
                    .child(self.t("Relocate"))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        cx.stop_propagation();
                        if s.target_card(id, w) {
                            s.storage_action(actions::StorageAction::Relocate, w, cx);
                        }
                    })),
            );
        } else if self.writable && (deleted || self.browse.scope.zone() != Zone::Library) {
            let action = if deleted {
                button("card-pin", "Restore", "arrow.uturn.backward")
            } else {
                button("card-pin", "Pin to Library", "pin")
            };
            bar = bar.child(action.on_click(cx.listener(move |s, _, w, cx| {
                cx.stop_propagation();
                if s.target_card(id, w) {
                    let action = if deleted {
                        ManagementAction::Restore
                    } else {
                        ManagementAction::Pin
                    };
                    s.change_cards(action, w, cx);
                }
            })));
        }
        bar.child(
            button("card-more", "More", "ellipsis").on_click(cx.listener(
                move |s, event: &ClickEvent, w, cx| s.card_menu(id, event.position(), w, cx),
            )),
        )
    }

    fn card_strip(
        &mut self,
        dark: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let now = cx.background_executor().now();
        if let Some(scroll) = self.motion.scroll {
            self.scroll
                .set_offset(point(px(scroll.draw(window, now)), px(0.)));
            if !scroll.running(now) {
                self.motion.scroll = None;
            }
        }
        let progress = self
            .motion
            .results
            .map_or(1., |tween| tween.draw(window, now))
            .clamp(0., 1.);
        let shift = motion::distance(12. * (1. - progress) * self.motion.stack_direction);
        if self
            .motion
            .reflow
            .as_ref()
            .is_some_and(|change| !change.progress.running(now))
        {
            self.motion.reflow = None;
        }
        let reflow = self
            .motion
            .reflow
            .as_ref()
            .map_or(1., |change| change.progress.draw(window, now));
        let stride = self.layout.width + 12.;
        let offset = -f32::from(self.scroll.offset().x);
        let mut leaving = Vec::new();
        if let Some(change) = &self.motion.reflow {
            for (index, item) in &change.removed {
                let card = Card {
                    item,
                    appearance: 1. - reflow,
                    zone: self.browse.scope.zone(),
                    size: self.size,
                    dark,
                    chinese: self.chinese,
                    selected: false,
                    hovered: false,
                    order: None,
                    command_number: None,
                    media: None,
                    highlight: None,
                    preview: None,
                };
                leaving.push(
                    div()
                        .absolute()
                        .top(px(12.))
                        .left(px(8. + *index as f32 * stride - offset))
                        .child(card.render(None).id(("leaving", item.row_id as u64))),
                );
            }
        }
        let blank = div()
            .opacity(progress)
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .pb(px(20.));
        if let Some(message) = &self.error {
            return blank
                .text_size(px(13.))
                .text_color(secondary_text_color(dark))
                .child(message.clone())
                .into_any_element();
        }
        if self.items().is_empty() {
            if self.loading {
                return blank.into_any_element();
            }
            let (title, message) = self.browse.empty_state(&self.query);
            return blank
                .debug_selector(|| "empty".into())
                .relative()
                .mx(px(-8.))
                .children(leaving)
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .max_w_full()
                        .truncate()
                        .child(self.t(title).replace("%@", self.query.trim())),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(secondary_text_color(dark))
                        .child(self.t(message)),
                )
                .into_any_element();
        }
        let overscan = if cfg!(windows) { 1 } else { 2 };
        let start = ((offset / stride) as usize).saturating_sub(overscan);
        let end = ((offset + f32::from(window.viewport_size().width)) / stride).ceil() as usize
            + overscan;
        let visible = start..end.min(self.items().len());
        self.motion.visible = start..end;
        if self.shown {
            self.load_previews(visible.clone(), cx);
            self.load_media(visible.clone(), cx);
        }
        let mut strip = div()
            .id("cards")
            .debug_selector(|| "cards".into())
            .flex()
            .min_w_0()
            .flex_1()
            .gap(px(12.))
            .px(px(8.))
            .pt(px(12.))
            .pb(px(16.))
            .overflow_x_scroll()
            .on_scroll_wheel(cx.listener(|sheet, _, _, _| sheet.motion.scroll = None))
            .track_scroll(&self.scroll);
        // Lightweight slots keep horizontal scroll targets stable for the entire page.
        for (index, item) in self.items().iter().enumerate() {
            if !visible.contains(&index) && Some(index) != self.selection.current() {
                strip = strip.child(
                    div()
                        .flex_shrink_0()
                        .w(px(self.layout.width))
                        .h(px(self.layout.height)),
                );
                continue;
            }
            let id = item.row_id;
            let hovered = self.shown && self.hovered == Some(id);
            let actions = motion::value(
                window,
                cx,
                ("quick-actions", id as u64),
                hovered as u8 as f32,
                motion::SNAPPY,
            )
            .clamp(0., 1.);
            let order = self.selection.ordered.iter().position(|i| *i == index);
            let origin = self
                .motion
                .reflow
                .as_ref()
                .and_then(|change| change.origins.get(&(id, item.id)));
            let (appearance, shift) = match origin {
                Some(None) => (reflow, 0.),
                Some(Some(previous)) => {
                    let steps = (*previous as f32 - index as f32).clamp(-2., 2.);
                    (1., motion::distance(steps * stride * (1. - reflow)))
                }
                None => (1., 0.),
            };
            let card = Card {
                item,
                appearance,
                zone: item.zone,
                size: self.size,
                dark,
                chinese: self.chinese,
                selected: order.is_some() && (self.shown || !item.is_sensitive),
                hovered,
                order: order
                    .filter(|_| self.selection.ordered.len() > 1)
                    .map(|i| i + 1),
                highlight: self.highlight.as_ref(),
                preview: self.previews.get(&id).and_then(Option::as_deref),
                media: self.media.get(&id).map(|(_, media)| media),
                command_number: (self.command_held && index < 9).then_some(index + 1),
            }
            .render(self.header_color(id))
            .left(px(shift))
            .id(("card", id as u64))
            .debug_selector(|| format!("card-{index}"))
            .when(hovered || actions > 0., |card| {
                let padding = 2. - motion::distance(1.5 * (1. - actions));
                card.child(
                    self.card_actions(index, dark, cx)
                        .opacity(actions)
                        .p(px(padding))
                        .top(px(cards::HEADER + 8. - padding))
                        .right(px(8. - padding))
                        .when(!hovered, |bar| {
                            bar.child(div().absolute().inset_0().occlude())
                        }),
                )
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    this.card_menu(id, event.position, window, cx)
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |sheet, event, _, _| {
                    sheet.press_card(index, event);
                }),
            )
            .on_click(
                cx.listener(move |this, event, window, cx| this.click_card(id, event, window, cx)),
            )
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.hovered = Some(id);
                    this.check_hovered_reference(id, cx);
                } else if this.hovered == Some(id) {
                    this.hovered = None;
                }
                cx.notify();
            }));
            strip = strip.child(card);
        }
        div()
            .relative()
            .left(px(shift))
            .opacity(progress)
            .flex()
            .flex_1()
            .w_full()
            .min_h_0()
            .mx(px(-8.))
            .gap(px(8.))
            .when(self.expanded.is_some(), |d| {
                d.child(
                    div()
                        .id("back")
                        .debug_selector(|| "back".into())
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(28.))
                        .h_full()
                        .cursor_pointer()
                        .child(control_symbol("chevron.left", 13, SymbolWeight::Regular))
                        .on_click(cx.listener(|this, _, _, cx| this.collapse(cx))),
                )
            })
            .child(strip)
            .children(leaving)
            .into_any_element()
    }
}
