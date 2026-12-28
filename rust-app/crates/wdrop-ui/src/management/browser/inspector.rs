use super::*;
use crate::{Runtime, cards::file_size, menus, primary_text_color};
use gpui::{ClipboardItem, HighlightStyle, Hsla, KeyDownEvent, Rgba, StyledText};
use wdrop_persistence::{ManagementAction, Representation};
use wdrop_platform::PasteRequest;

impl ManagementWindow {
    pub(super) fn browser_inspector(&self, dark: bool, cx: &mut Context<Self>) -> Div {
        let pane = div()
            .debug_selector(|| "browser-inspector".into())
            .w(px(INSPECTOR))
            .flex_shrink_0()
            .h_full()
            .overflow_hidden()
            .border_l_1()
            .border_color(card_border_color(dark))
            .bg(rgba(if dark { 0xffffff06 } else { 0x00000004 }))
            .capture_any_mouse_down(cx.listener(|this, _, window, _| window.focus(&this.focus)));
        let item = self.inspected_item().or_else(|| {
            let (row, uuid, false) = self.browser.inspector.target? else {
                return None;
            };
            self.rows
                .iter()
                .find(|item| item.row_id == row && item.id == uuid && !item.is_sensitive)
        });
        let Some(item) = item else {
            let (icon, title, hint) = if self.selected.len() > 1 {
                (
                    "square.stack.3d.up",
                    self.t("%lld items selected")
                        .replace("%lld", &self.selected.len().to_string()),
                    "Use the action bar below to organize or delete them together.",
                )
            } else {
                (
                    "sidebar.trailing",
                    self.t("No Selection"),
                    "Select an item to preview it here, or press Space to open it in a window.",
                )
            };
            return pane
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .p(px(20.))
                .gap(px(8.))
                .text_color(secondary_text_color(dark))
                .text_center()
                .child(symbol(icon, 0x909095, 26.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .line_height(px(16.))
                        .child(self.t(hint)),
                );
        };
        let kind = self.t(&format!("kind.single.{}", item.kind));
        let title = if item.is_sensitive {
            self.t("Sensitive content")
        } else if item.title.is_empty() {
            kind.clone()
        } else {
            item.title.clone()
        };
        let masked = item.is_sensitive && !self.browser.inspector.revealed;
        let detail = div()
            .flex()
            .flex_col()
            .w_full()
            .p(px(14.))
            .gap(px(14.))
            .child(self.preview_surface(item, dark, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .overflow_hidden()
                            .max_h(px(54.))
                            .line_height(px(18.))
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(secondary_text_color(dark))
                            .child(kind),
                    ),
            )
            .when(!masked, |el| {
                el.child(self.inspector_buttons(item, dark, cx))
                    .child(div().h(px(1.)).bg(card_border_color(dark)))
                    .child(self.inspector_metadata(item, dark))
            });
        pane.child(
            div()
                .id(("inspector-scroll", item.row_id as u64))
                .size_full()
                .overflow_y_scroll()
                .child(detail),
        )
    }

    fn preview_surface(
        &self,
        item: &ItemSummary,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = item.row_id;
        let inspector = &self.browser.inspector;
        let surface = div()
            .w_full()
            .overflow_hidden()
            .rounded(px(10.))
            .flex()
            .flex_col()
            .bg(rgba(if dark { 0xffffff0d } else { 0x0000000d }));
        if item.is_sensitive && !inspector.revealed {
            return surface
                .h(px(150.))
                .items_center()
                .justify_center()
                .gap(px(8.))
                .debug_selector(|| "inspector-masked".into())
                .text_size(px(12.))
                .text_color(secondary_text_color(dark))
                .child(symbol("eye.slash", 0x96969b, 24.))
                .child(self.t("Sensitive content"))
                .child(
                    self.action_button(
                        self.t("Reveal"),
                        dark,
                        cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus);
                            if this
                                .inspected_item()
                                .is_some_and(|row| row.row_id == id && row.is_sensitive)
                            {
                                this.browser.inspector.revealed = true;
                                cx.notify();
                            }
                        }),
                    )
                    .debug_selector(|| "inspector-reveal".into())
                    .text_color(primary_text_color(dark)),
                )
                .into_any_element();
        }
        let detail = inspector.detail.as_ref();
        if item.is_file || item.kind == "image" {
            let thumbnail =
                detail.and_then(|d| d.media.preview_image(inspector.hovering_image, false));
            let media = div()
                .id(("inspector-image", id as u64))
                .debug_selector(|| "inspector-image".into())
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if this.inspected_item().is_some_and(|item| item.row_id == id) {
                        this.browser.inspector.hovering_image = *hovered;
                        cx.notify();
                    }
                }))
                .flex()
                .w_full()
                .h(px(164.))
                .p(px(8.))
                .items_center()
                .justify_center()
                .when(thumbnail.is_none(), |el| {
                    el.child(symbol(table::kind_symbol(item), 0x949499, 30.))
                })
                .when_some(thumbnail, |el, image| el.child(image));
            let surface = surface.child(media);
            return match detail.and_then(|d| d.text.as_deref()) {
                Some(text) => surface
                    .child(self.inspector_text(item, text, cx))
                    .into_any_element(),
                None => surface.into_any_element(),
            };
        }
        let text = detail
            .and_then(|d| d.text.as_deref())
            .unwrap_or(&item.search_text);
        if item.kind == "color"
            && let Ok(color) = Rgba::try_from(text)
        {
            return surface.child(color_preview(color)).into_any_element();
        }
        surface
            .child(self.inspector_text(item, text, cx))
            .into_any_element()
    }

    fn inspector_text(&self, item: &ItemSummary, text: &str, cx: &mut Context<Self>) -> AnyElement {
        let id = item.row_id;
        let selection = self.browser.inspector.text_selection.clone();
        let mut preview = StyledText::new(text.to_owned());
        if !selection.is_empty() && text.get(selection.clone()).is_some() {
            preview = preview.with_highlights([(
                selection,
                HighlightStyle {
                    background_color: Some(rgba(0x0a84ff60).into()),
                    ..Default::default()
                },
            )]);
        }
        let layout = preview.layout().clone();
        let drag = layout.clone();
        let copy = layout.clone();
        div()
            .w_full()
            .min_h(px(120.))
            .max_h(px(220.))
            .child(
                div()
                    .id(("inspector-text", id as u64))
                    .debug_selector(|| "inspector-text".into())
                    .w_full()
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .focusable()
                    .cursor_text()
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .when(item.kind == "link", |el| el.font_family("Menlo"))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            let start = layout
                                .index_for_position(event.position)
                                .unwrap_or_else(|i| i);
                            let inspector = &mut this.browser.inspector;
                            inspector.text_anchor = Some(start);
                            inspector.text_selection = start..start;
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                        let inspector = &mut this.browser.inspector;
                        if event.dragging()
                            && let Some(start) = inspector.text_anchor
                        {
                            let end = drag
                                .index_for_position(event.position)
                                .unwrap_or_else(|i| i);
                            inspector.text_selection = start.min(end)..start.max(end);
                            cx.notify();
                        }
                    }))
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        let inspector = &mut this.browser.inspector;
                        inspector.text_anchor = None;
                        if !inspector.text_selection.is_empty() {
                            inspector.text_selection = 0..0;
                            cx.notify();
                        }
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        let primary =
                            event.keystroke.modifiers.platform || event.keystroke.modifiers.control;
                        if !primary || this.confirmation.is_some() {
                            return;
                        }
                        let selection = &mut this.browser.inspector.text_selection;
                        match event.keystroke.key.as_str() {
                            "a" => {
                                *selection = 0..copy.len();
                                cx.notify();
                            }
                            "c" => {
                                if selection.start < selection.end
                                    && this.section != Section::RecentlyDeleted
                                    && let Some(text) = copy.text().get(selection.clone())
                                {
                                    this.copy_inspector_text(text, cx);
                                }
                            }
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
                    .child(div().p(px(10.)).child(preview)),
            )
            .into_any_element()
    }

    fn copy_inspector_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(runtime) = cx.try_global::<Runtime>() {
            let Ok(board) = runtime.0.read_with(cx, |sheet, _| sheet.pasteboard.clone()) else {
                return;
            };
            if let Err(error) =
                PasteRequest::prepare(board).write(&[Representation::plain_text(text)])
            {
                self.show_notice(error, cx);
            }
        } else {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
        }
    }

    fn inspector_buttons(&self, item: &ItemSummary, dark: bool, cx: &mut Context<Self>) -> Div {
        let id = item.row_id;
        let deleted = self.section == Section::RecentlyDeleted;
        let tint = if dark { 0xe3e3e8 } else { 0x37373c };
        let mut buttons = div().w_full().flex().gap(px(8.)).child(
            self.action_button(
                self.t("View Item"),
                dark,
                cx.listener(move |this, _, window, cx| {
                    window.focus(&this.focus);
                    this.preview_item(id, cx);
                }),
            )
            .flex_1()
            .justify_center()
            .gap(px(5.))
            .child(symbol("eye", tint, 13.)),
        );
        if !deleted {
            buttons = buttons.child(
                self.action_button(
                    self.t("Copy"),
                    dark,
                    cx.listener(|this, _, window, cx| {
                        window.focus(&this.focus);
                        this.copy_items(this.selected_items(), false, cx);
                    }),
                )
                .flex_1()
                .justify_center()
                .gap(px(5.))
                .child(symbol("doc.on.doc", tint, 13.)),
            );
        }
        if self.writable
            && let Some(uuid) = item.id
        {
            if deleted {
                buttons = buttons
                    .child(
                        self.action_button(
                            self.t("Restore"),
                            dark,
                            cx.listener(move |this, _, window, cx| {
                                window.focus(&this.focus);
                                this.manage(vec![(id, uuid)], ManagementAction::Restore, cx);
                            }),
                        )
                        .flex_1()
                        .justify_center()
                        .gap(px(5.))
                        .child(symbol("arrow.uturn.backward", tint, 12.)),
                    )
                    .child(
                        self.action_button(
                            String::new(),
                            dark,
                            cx.listener(|this, _, window, cx| {
                                window.focus(&this.focus);
                                this.remove_selection(cx);
                            }),
                        )
                        .px(px(8.))
                        .child(symbol("trash", 0xff453a, 13.)),
                    );
            } else if self.section == Section::Clipboard {
                buttons = buttons.child(
                    self.action_button(
                        String::new(),
                        dark,
                        cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus);
                            this.manage(vec![(id, uuid)], ManagementAction::Pin, cx);
                        }),
                    )
                    .px(px(8.))
                    .child(symbol("pin", tint, 13.)),
                );
            }
        }
        buttons
    }

    fn inspector_metadata(&self, item: &ItemSummary, dark: bool) -> Div {
        let detail = self.browser.inspector.detail.as_ref();
        let bytes = item.byte_size.or_else(|| detail.and_then(|d| d.bytes));
        let mut fields = vec![];
        if let Some(source) = self.browser_source(item) {
            fields.push(("Source", source));
        }
        if let Some(category) = self.browser_category(item) {
            fields.push(("Category", category));
        }
        if item.is_file {
            let label = match detail.and_then(|d| d.health) {
                Some(wdrop_domain::ReferenceHealth::Missing) => "The original file can't be found.",
                Some(wdrop_domain::ReferenceHealth::Unavailable) => "Unavailable",
                _ => menus::storage_key(item.storage),
            };
            fields.push(("Storage", self.t(label)));
        }
        if let Some(bytes) = bytes.filter(|&b| b > 0) {
            fields.push(("Size", file_size(bytes, self.chinese)));
        } else if !item.is_file && item.kind != "image" {
            fields.push((
                "Length",
                self.t("%@ characters")
                    .replace("%@", &item.text_character_count.to_string()),
            ));
        }
        let date_label = if self.section == Section::RecentlyDeleted {
            "Date Deleted"
        } else {
            "Date Added"
        };
        fields.push((date_label, self.browser_date(item, detail)));
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(7.))
            .children(fields.into_iter().map(|(key, text)| {
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .line_height(px(15.))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .text_color(secondary_text_color(dark))
                            .child(self.t(key)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .max_h(px(30.))
                            .overflow_hidden()
                            .text_size(px(11.5))
                            .text_right()
                            .child(text),
                    )
            }))
    }
}

fn color_preview(color: Rgba) -> Div {
    let [r, g, b] = [color.r, color.g, color.b].map(|v| (v * 255.).round() as u8);
    let hsl = Hsla::from(color);
    let hue = (hsl.h * 360.).round() as u32 % 360;
    div()
        .flex()
        .flex_col()
        .child(div().w_full().h(px(110.)).bg(color))
        .child(
            div()
                .flex()
                .flex_col()
                .p(px(9.))
                .gap(px(3.))
                .font_family("Menlo")
                .text_size(px(11.))
                .child(format!("#{r:02X}{g:02X}{b:02X}"))
                .child(div().opacity(0.7).child(format!("rgb({r}, {g}, {b})")))
                .child(div().opacity(0.7).child(format!(
                    "hsl({hue}, {:.0}%, {:.0}%)",
                    hsl.s * 100.,
                    hsl.l * 100.
                ))),
        )
}
