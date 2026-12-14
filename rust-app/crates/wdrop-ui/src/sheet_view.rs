use super::*;
use cards::Card;
use gpui::{
    AnyElement, ClickEvent, ElementInputHandler, FontWeight, MouseButton, PathBuilder,
    PromptButton, PromptLevel, WindowAppearance, canvas, div, rgb, rgba,
};
use menus::Menu;

impl Render for SheetWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let focused = self.search_input.read(cx).focus_handle().is_focused(window);
        let root = div()
            .size_full()
            .pt(px(16.))
            .px(px(12.))
            .text_color(primary_text_color(dark));
        if !self.shown {
            return root;
        }
        root.child(
            div()
                .flex()
                .flex_col()
                .size_full()
                .track_focus(&self.focus_handle)
                .on_key_down(cx.listener(Self::on_key_down))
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
                .rounded_tl(px(24.))
                .rounded_tr(px(24.))
                .bg(sheet_surface_color(dark))
                .shadow_lg()
                .pt(px(14.))
                .px(px(16.))
                .child(self.top_bar(focused, dark, cx))
                .child(self.card_strip(dark, window, cx))
                .children(self.popup_element(dark, cx)),
        )
    }
}

impl SheetWindow {
    pub(super) fn prompt_retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.save_prompt_open || !self.pending_save_failure() {
            return;
        }
        self.save_prompt_open = true;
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
        cx.spawn(async move |weak, cx| {
            let retry = matches!(answer.await, Ok(0));
            let _ = weak.update(cx, |sheet, _| {
                sheet.save_prompt_open = false;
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
        let fallback = self.popup.is_none();
        let icon = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                // Register the same IME target while the panel itself owns focus.
                // AppKit can deliver its first marked string before a new frame is painted.
                if fallback {
                    window.handle_input(&focus, ElementInputHandler::new(bounds, input), cx);
                }
                let center = bounds.center() - point(px(1.5), px(1.5));
                let mut path = PathBuilder::stroke(px(1.7));
                for i in 0..=32 {
                    let angle = std::f32::consts::TAU * i as f32 / 32.;
                    let p = center + point(px(angle.cos() * 5.), px(angle.sin() * 5.));
                    if i == 0 {
                        path.move_to(p);
                    } else {
                        path.line_to(p);
                    }
                }
                path.move_to(center + point(px(3.6), px(3.6)));
                path.line_to(center + point(px(8.), px(8.)));
                if let Ok(path) = path.build() {
                    window.paint_path(path, tint);
                }
            },
        )
        .size(px(18.))
        .flex_shrink_0();
        div()
            .id("search")
            .debug_selector(|| "search".into())
            .flex()
            .items_center()
            .min_w_0()
            .h(px(30.))
            .w(px(if expanded { 280. } else { 30. }))
            .rounded_full()
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.focus_search(window, cx);
                }),
            )
            .when(expanded, |d| {
                d.px(px(10.))
                    .gap(px(6.))
                    .border_1()
                    .border_color(if focused {
                        rgba(0x0a84ff99)
                    } else {
                        card_border_color(dark)
                    })
                    .bg(if dark {
                        rgba(0xffffff29)
                    } else {
                        rgb(0xffffff)
                    })
            })
            .when(!expanded, |d| {
                d.justify_center().hover(|d| d.bg(tab_track_color(dark)))
            })
            .child(icon)
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .text_size(px(13.))
                    .when(expanded, |d| d.flex_1())
                    .when(!expanded, |d| d.w(px(0.)))
                    .child(self.search_input.clone()),
            )
            .when(!self.query.is_empty(), |d| {
                d.child(
                    div()
                        .id("clear-query")
                        .debug_selector(|| "clear-query".into())
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .size(px(15.))
                        .bg(secondary_text_color(dark))
                        .text_color(card_fill_color(dark))
                        .text_size(px(13.))
                        .child("×")
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.search_input
                                .update(cx, |input, cx| input.set_text("", cx));
                            this.focus_search(window, cx);
                        })),
                )
            })
    }

    fn top_bar(
        &self,
        focused: bool,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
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
                    .child(self.search_control(focused, dark, cx))
                    .when(self.paused, |bar| {
                        let (id, icon, title) = if self.pending_save_failure() {
                            ("save-failure", "⚠︎", "Can't Save · Recording Paused")
                        } else {
                            ("resume-recording", "⏸︎", "Recording Paused · Resume")
                        };
                        bar.child(
                            div()
                                .id(id)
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
                                .text_color(if dark { rgb(0xff9f0a) } else { rgb(0xff9500) })
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .child(icon)
                                .child(div().min_w_0().truncate().child(self.t(title)))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if this.pending_save_failure() {
                                        this.prompt_retry(window, cx);
                                    } else {
                                        this.resume(cx);
                                    }
                                })),
                        )
                    })
                    .when_some(self.notice.clone(), |bar, text| {
                        bar.child(
                            div()
                                .ml(px(8.))
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .child(text),
                        )
                    }),
            )
            .child(center)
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
                            .size(px(30.))
                            .flex_shrink_0()
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(tab_track_color(dark)))
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("⋯")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.more_menu(window, cx)),
                            ),
                    ),
            )
    }

    fn tabs(&self, dark: bool, cx: &mut Context<Self>) -> gpui::Div {
        let mut track = div()
            .debug_selector(|| "sheet-tabs".into())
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
                .child(div().max_w(px(160.)).truncate().child(title.to_owned()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.browse.scope.zone() != zone {
                        this.choose(Choice::View(zone.into()), cx);
                    }
                }));
            let segment = div()
                .flex()
                .items_center()
                .h(px(26.))
                .text_size(px(13.))
                .rounded_full()
                .when(selected, |d| {
                    d.bg(selected_tab_color(dark))
                        .shadow_sm()
                        .font_weight(FontWeight::SEMIBOLD)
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
                            .hover(|s| s.bg(tab_track_color(dark)))
                            .cursor_pointer()
                            .items_center()
                            .justify_center()
                            .text_color(secondary_text_color(dark))
                            .child("⌄")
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
                    .child(title),
            )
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
                    .hover(|s| s.bg(tab_track_color(dark)))
                    .child("×")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(current) = this.selection.current() {
                            this.selection.select(current);
                        }
                        cx.notify();
                    })),
            )
    }

    pub(super) fn reveal_selection(&self) {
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
        if self.loading {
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
            self.reveal_selection();
            if event.click_count() == 2 && !modifiers.platform && !modifiers.shift {
                self.export_selection(Some(index), true, false, window, cx);
            }
        }
        cx.notify();
    }

    fn card_strip(&mut self, dark: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let blank = div()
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
        let stride = self.layout.width + 12.;
        let offset = -f32::from(self.scroll.offset().x);
        let start = ((offset / stride) as usize).saturating_sub(2);
        let end = ((offset + f32::from(window.viewport_size().width)) / stride).ceil() as usize + 2;
        let visible = start..end.min(self.items().len());
        self.load_previews(visible.clone(), cx);
        self.load_media(visible.clone(), cx);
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
            let order = self.selection.ordered.iter().position(|i| *i == index);
            let card = Card {
                item,
                zone: self.browse.scope.zone(),
                size: self.size,
                dark,
                chinese: self.chinese,
                selected: order.is_some(),
                hovered: self.hovered == Some(id),
                order: order
                    .filter(|_| self.selection.ordered.len() > 1)
                    .map(|i| i + 1),
                highlight: self.highlight.as_ref(),
                preview: self.previews.get(&id).and_then(Option::as_deref),
                media: self.media.get(&id),
                command_number: (self.command_held && index < 9).then_some(index + 1),
            }
            .render()
            .id(("card", id as u64))
            .debug_selector(|| format!("card-{index}"))
            .on_click(
                cx.listener(move |this, event, window, cx| this.click_card(id, event, window, cx)),
            )
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.hovered = Some(id);
                } else if this.hovered == Some(id) {
                    this.hovered = None;
                }
                cx.notify();
            }));
            strip = strip.child(card);
        }
        div()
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
                        .text_size(px(22.))
                        .child("‹")
                        .on_click(cx.listener(|this, _, _, cx| this.collapse(cx))),
                )
            })
            .child(strip)
            .into_any_element()
    }
}
