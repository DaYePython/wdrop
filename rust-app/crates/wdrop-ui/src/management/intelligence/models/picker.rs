use super::*;
use crate::management::browser::thumb_height;
use crate::management_settings::menu_button;
use gpui::{
    Bounds, Corner, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, UniformListScrollHandle,
    anchored, point, rgba, uniform_list,
};

const ROW_HEIGHT: f32 = 28.;
const MAX_ROWS: usize = 12;
const MENU_CHROME: f32 = 86.;

pub(in crate::management::intelligence) struct Picker {
    pub(super) index: usize,
    anchor: Bounds<Pixels>,
    search: Entity<TextInput>,
    matches: Vec<usize>,
    cursor: usize,
    rows: usize,
    scroll: UniformListScrollHandle,
    drag: Option<Pixels>,
}

pub(super) fn button(form: &Form, index: usize, ready: bool) -> Stateful<Div> {
    let button = menu_button(("choose", index), form.t("Choose"), form.dark);
    if !ready || !form.m.writable {
        return button.opacity(0.45).cursor_default();
    }
    let (button, bounds) = controls::track_bounds(button);
    controls::focusable(button, form.dark).on_click(form.cx.listener(
        move |manager, _, window, cx| {
            let Some(anchor) = bounds.get() else { return };
            if !commit_draft(manager, index, cx) {
                return;
            }
            let search =
                cx.new(|cx| TextInput::new(cx, crate::localized("Search", manager.chinese, false)));
            cx.subscribe(&search, |manager, input, _: &TextChanged, cx| {
                if let Some(picker) = &mut manager.intelligence.model_picker
                    && picker.search == input
                {
                    picker.filter(&manager.intelligence.models[picker.index], cx);
                    cx.notify();
                }
            })
            .detach();
            let space = anchor
                .top()
                .max(window.viewport_size().height - anchor.bottom());
            let rows = ((f32::from(space) - MENU_CHROME) / ROW_HEIGHT) as usize;
            let mut picker = Picker {
                index,
                anchor,
                search,
                matches: Vec::new(),
                cursor: 0,
                rows: rows.clamp(3, MAX_ROWS),
                scroll: UniformListScrollHandle::new(),
                drag: None,
            };
            picker.filter(&manager.intelligence.models[index], cx);
            manager.intelligence.model_picker = Some(picker);
            window.focus(&manager.focus);
            cx.notify();
        },
    ))
}

impl Picker {
    pub(super) fn filter(&mut self, model: &Model, cx: &App) {
        let query = self.search.read(cx).text().trim().to_lowercase();
        self.matches = model
            .models
            .iter()
            .enumerate()
            .filter_map(|(index, name)| {
                (query.is_empty() || name.to_lowercase().contains(&query)).then_some(index)
            })
            .collect();
        let selected = model.settings.as_ref().map(Settings::model);
        self.cursor = self
            .matches
            .iter()
            .position(|&index| Some(model.models[index].as_str()) == selected)
            .unwrap_or(0);
        self.drag = None;
        self.scroll_to(self.cursor.saturating_sub(self.rows / 2));
    }

    fn scroll_to(&self, first: usize) {
        let first = first.min(self.matches.len().saturating_sub(self.rows));
        self.scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), -px(first as f32 * ROW_HEIGHT)));
    }

    fn visible_rows(&self) -> std::ops::Range<usize> {
        let top = -f32::from(self.scroll.0.borrow().base_handle.offset().y) / ROW_HEIGHT;
        top.ceil() as usize..(top.floor() as usize + self.rows).min(self.matches.len())
    }

    fn move_cursor(&mut self, key: &str) {
        let visible = self.visible_rows();
        let forward = matches!(key, "down" | "pagedown");
        let page = matches!(key, "pageup" | "pagedown");
        let step = if page { self.rows } else { 1 };
        if !visible.contains(&self.cursor) {
            self.cursor = if forward {
                visible.start
            } else {
                visible.end.saturating_sub(1)
            };
        } else if forward {
            self.cursor = (self.cursor + step).min(self.matches.len() - 1);
        } else {
            self.cursor = self.cursor.saturating_sub(step);
        }
        if page && !visible.contains(&self.cursor) {
            let first = if forward {
                visible.start + self.rows
            } else {
                visible.start.saturating_sub(self.rows)
            };
            self.scroll_to(first);
        } else if self.cursor < visible.start {
            self.scroll_to(self.cursor);
        } else if self.cursor >= visible.end {
            self.scroll_to((self.cursor + 1).saturating_sub(self.rows));
        }
    }

    fn drag_to(&self, position: Pixels) {
        let Some(grab) = self.drag else { return };
        let scroll = &self.scroll.0.borrow().base_handle;
        let height = f32::from(scroll.bounds().size.height);
        let range = scroll.max_offset().height;
        let travel = height - thumb_height(height, height + f32::from(range));
        if travel > 0. {
            let progress =
                (f32::from(position - scroll.bounds().top() - grab) / travel).clamp(0., 1.);
            scroll.set_offset(point(px(0.), -range * progress));
        }
    }

    fn scrollbar(&self, height: f32, dark: bool, cx: &Cx) -> Div {
        let content = self.matches.len() as f32 * ROW_HEIGHT;
        let thumb = thumb_height(height, content);
        let offset = -f32::from(self.scroll.0.borrow().base_handle.offset().y);
        let top = (height - thumb) * (offset / (content - height)).clamp(0., 1.);
        div()
            .absolute()
            .right_0()
            .top_0()
            .w(px(14.))
            .h_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |manager, event: &MouseDownEvent, _, cx| {
                    let Some(picker) = &mut manager.intelligence.model_picker else {
                        return;
                    };
                    let local =
                        event.position.y - picker.scroll.0.borrow().base_handle.bounds().top();
                    picker.drag = Some(if (px(top)..=px(top + thumb)).contains(&local) {
                        local - px(top)
                    } else {
                        px(thumb * 0.5)
                    });
                    picker.drag_to(event.position.y);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("model-scroll-thumb")
                    .debug_selector(|| "model-scroll-thumb".into())
                    .absolute()
                    .left(px(3.))
                    .top(px(top + 2.))
                    .w(px(8.))
                    .h(px(thumb - 4.))
                    .rounded_full()
                    .bg(rgba(if dark { 0xffffff80 } else { 0x00000055 }))
                    .hover(|style| style.bg(rgba(if dark { 0xffffffaa } else { 0x00000088 }))),
            )
    }

    fn list(&self, model: &Model, chinese: bool, dark: bool, cx: &Cx) -> Div {
        let height = self.rows.min(model.models.len()) as f32 * ROW_HEIGHT;
        let list = div()
            .debug_selector(|| "model-results".into())
            .relative()
            .h(px(height))
            .w_full();
        if self.matches.is_empty() {
            let query = self.search.read(cx).text();
            return list.child(
                div()
                    .p(px(8.))
                    .truncate()
                    .text_color(crate::secondary_text_color(dark))
                    .child(
                        crate::localized("No Results for “%@”", chinese, false)
                            .replace("%@", query),
                    ),
            );
        }
        let results = uniform_list(
            ("available-models", self.index),
            self.matches.len(),
            cx.processor(move |manager, range: std::ops::Range<usize>, _, cx| {
                let Some(picker) = &manager.intelligence.model_picker else {
                    return Vec::new();
                };
                let model = &manager.intelligence.models[picker.index];
                range
                    .map(|position| {
                        let index = picker.matches[position];
                        let name = &model.models[index];
                        let current = model
                            .settings
                            .as_ref()
                            .is_some_and(|settings| settings.model() == name);
                        let id = if picker.index == 0 {
                            "decision-model"
                        } else {
                            "general-model"
                        };
                        let selected = position == picker.cursor;
                        div()
                            .id((id, index))
                            .debug_selector(|| format!("{id}-{index}"))
                            .h(px(ROW_HEIGHT))
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .pl(px(6.))
                            .pr(px(16.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .relative()
                            .child(crate::motion::animate(
                                "cursor",
                                selected as u8 as f32,
                                crate::motion::PRESS,
                                move |amount| {
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .rounded(px(5.))
                                        .bg(controls::accent(dark))
                                        .opacity(amount)
                                },
                            ))
                            .when(selected, |row| row.text_color(rgb(0xffffff)))
                            .on_mouse_move(cx.listener(
                                move |manager, event: &MouseMoveEvent, _, cx| {
                                    if let Some(picker) = &mut manager.intelligence.model_picker
                                        && !event.dragging()
                                        && picker.cursor != position
                                    {
                                        picker.cursor = position;
                                        cx.notify();
                                    }
                                },
                            ))
                            .child(div().w(px(14.)).flex_shrink_0().when(current, |check| {
                                check.child(crate::control_symbol(
                                    "checkmark",
                                    11,
                                    crate::SymbolWeight::Medium,
                                ))
                            }))
                            .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                            .tooltip(controls::help(name.clone(), dark))
                            .on_click(cx.listener(move |manager, _, window, cx| {
                                manager.pick_model(index, window, cx);
                            }))
                    })
                    .collect()
            }),
        )
        .track_scroll(self.scroll.clone())
        .size_full();
        list.child(results)
            .when(self.matches.len() > self.rows, |list| {
                list.child(self.scrollbar(height, dark, cx))
            })
    }
}

impl ManagementWindow {
    pub(in crate::management) fn dismiss_model_picker(&mut self, window: &mut Window, cx: &mut Cx) {
        if self.intelligence.model_picker.take().is_some() {
            window.focus(&self.focus);
            cx.notify();
        }
    }

    fn pick_model(&mut self, index: usize, window: &mut Window, cx: &mut Cx) {
        let Some(picker) = &self.intelligence.model_picker else {
            return;
        };
        let slot = picker.index;
        let model = &self.intelligence.models[slot];
        if let Some(inputs) = &model.inputs
            && let Some(name) = model.models.get(index)
        {
            inputs.name.update(cx, |input, cx| input.set_text(name, cx));
            commit_draft(self, slot, cx);
        }
        self.dismiss_model_picker(window, cx);
    }

    pub(in crate::management) fn handle_model_picker_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        let Some(picker) = &mut self.intelligence.model_picker else {
            return false;
        };
        if picker.search.read(cx).is_composing() {
            return true;
        }
        match key {
            "escape" | "tab" => self.dismiss_model_picker(window, cx),
            "up" | "down" | "pageup" | "pagedown" if !picker.matches.is_empty() => {
                picker.move_cursor(key);
                cx.notify();
            }
            "enter" | "return" => {
                let slot = picker.index;
                if picker.visible_rows().contains(&picker.cursor) {
                    let index = picker.matches[picker.cursor];
                    self.pick_model(index, window, cx);
                } else if self.intelligence.models[slot].models.is_empty() {
                    request(self, slot, true, cx);
                    cx.notify();
                }
            }
            _ => return true,
        }
        window.prevent_default();
        cx.stop_propagation();
        true
    }

    pub(in crate::management) fn model_picker_overlay(
        &self,
        dark: bool,
        window: &mut Window,
        cx: &mut Cx,
    ) -> Option<AnyElement> {
        let picker = self.intelligence.model_picker.as_ref()?;
        let index = picker.index;
        let model = &self.intelligence.models[index];
        let loaded = !model.models.is_empty();
        let pending = model.request.is_some();
        let label = if pending {
            "Working"
        } else if loaded {
            "Reload Models"
        } else {
            "Load Models"
        };
        let mut menu = div()
            .id("model-picker")
            .debug_selector(|| "model-picker".into())
            .flex()
            .flex_col()
            .w(px(if loaded { 446. } else { 204. }))
            .p(px(5.))
            .gap(px(4.))
            .bg(crate::card_fill_color(dark))
            .rounded(px(10.))
            .shadow_lg()
            .border_1()
            .border_color(crate::card_border_color(dark))
            .on_mouse_down_out(
                cx.listener(|manager, _, window, cx| manager.dismiss_model_picker(window, cx)),
            );
        if loaded {
            let focus = picker.search.read(cx).focus_handle().clone();
            let progress = crate::motion::changed(
                window,
                cx,
                "available-models",
                picker.search.read(cx).text().to_owned(),
                false,
            );
            if !focus.is_focused(window) {
                window.focus(&focus);
            }
            menu = menu
                .child(
                    div()
                        .debug_selector(|| "model-filter".into())
                        .flex()
                        .items_center()
                        .h(px(30.))
                        .px(px(8.))
                        .gap(px(6.))
                        .rounded(px(6.))
                        .bg(rgba(if dark { 0xffffff15 } else { 0x0000000b }))
                        .on_mouse_down(MouseButton::Left, move |_, window, _| window.focus(&focus))
                        .child(crate::tinted_symbol(
                            "magnifyingglass",
                            crate::secondary_text_color(dark),
                            14.,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .h_full()
                                .min_w_0()
                                .child(picker.search.clone()),
                        ),
                )
                .child(
                    picker
                        .list(model, self.chinese, dark, cx)
                        .opacity(0.65 + 0.35 * progress),
                )
                .child(div().h(px(1.)).bg(crate::card_border_color(dark)));
        }
        let load = div()
            .id(("load-models", index))
            .debug_selector(|| format!("load-models-{index}"))
            .flex()
            .items_center()
            .h(px(ROW_HEIGHT))
            .px(px(8.))
            .gap(px(8.))
            .rounded(px(5.))
            .child(crate::tinted_symbol(
                "arrow.triangle.2.circlepath",
                crate::secondary_text_color(dark),
                13.,
            ))
            .child(self.t(label))
            .when(pending, |row| row.opacity(0.6))
            .when(!pending, |row| {
                row.cursor_pointer()
                    .hover(move |style| style.bg(controls::accent(dark)).text_color(rgb(0xffffff)))
                    .on_click(cx.listener(move |manager, _, _, cx| {
                        request(manager, index, true, cx);
                        cx.notify();
                    }))
            });
        menu = menu.child(load);
        let below = window.viewport_size().height - picker.anchor.bottom();
        let menu_height = if loaded {
            MENU_CHROME + picker.rows.min(model.models.len()) as f32 * ROW_HEIGHT
        } else {
            ROW_HEIGHT + 18.
        };
        let (corner, position) = if below < px(menu_height) && below < picker.anchor.top() {
            (
                Corner::BottomRight,
                point(picker.anchor.right(), picker.anchor.top() - px(4.)),
            )
        } else {
            (
                Corner::TopRight,
                point(picker.anchor.right(), picker.anchor.bottom() + px(4.)),
            )
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_move(cx.listener(|manager, event: &MouseMoveEvent, _, cx| {
                    if let Some(picker) = &manager.intelligence.model_picker
                        && picker.drag.is_some()
                        && event.dragging()
                    {
                        picker.drag_to(event.position.y);
                        cx.notify();
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|manager, _, _, _| {
                        if let Some(picker) = &mut manager.intelligence.model_picker {
                            picker.drag = None;
                        }
                    }),
                )
                .child(
                    anchored()
                        .anchor(corner)
                        .position(position)
                        .snap_to_window_with_margin(px(6.))
                        .child(crate::motion::enter(
                            "model-panel",
                            crate::motion::HOVER,
                            move |amount| menu.opacity(amount),
                        )),
                )
                .into_any_element(),
        )
    }
}

#[cfg(all(test, feature = "native-smoke"))]
mod tests {
    use super::*;
    use crate::management::Destination;
    use gpui::{Modifiers, ScrollDelta, ScrollWheelEvent, TestAppContext, VisualTestContext, size};
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx.debug_bounds(selector).expect(selector);
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn long_model_menu_scrolls_filters_and_commits_the_selected_name(cx: &mut TestAppContext) {
        if !credentials::in_fixture_process() {
            return;
        }
        Platform::isolate_smoke_preferences();
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        wdrop_persistence::DatabaseWriter::open(&database).unwrap();
        let provider = Provider::ResponsesClassifier;
        client::select_provider(provider);
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        Platform::set_preference_fields(provider.fields(), "", &address);
        let general = Provider::Responses;
        client::select_provider(general);
        Platform::set_preference_fields(general.fields(), "", &address);
        client::store_key(general, Some("general-fixture")).unwrap();
        let service = std::thread::spawn(move || {
            for count in [1500, 1501, 3] {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut lines = BufReader::new(&stream).lines();
                assert!(
                    lines
                        .next()
                        .unwrap()
                        .unwrap()
                        .starts_with("GET /v1/models ")
                );
                for line in lines {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                let data: Vec<_> = (0..count)
                    .map(|index| {
                        let name = format!("provider/collection/model-{index:04}");
                        serde_json::json!({ "id": name })
                    })
                    .collect();
                let body = serde_json::json!({ "data": data }).to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        client::store_key(provider, Some("fixture-key")).unwrap();
        cx.update(TextInput::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| {
            ManagementWindow::new(database, true, true, Destination::Settings, window, cx)
        });
        cx.simulate_resize(size(px(760.), px(480.)));
        view.update(cx, |manager, cx| {
            manager.settings_page(SettingsPage::Models, cx);
        });
        cx.run_until_parked();
        let anchor = cx.debug_bounds("choose-0").unwrap();
        assert!(cx.debug_bounds("load-models-0").is_none());
        click(cx, "choose-0");
        assert!(cx.debug_bounds("load-models-0").is_some());
        cx.simulate_keystrokes("escape");
        assert!(view.read_with(cx, |manager, _| manager.intelligence.model_picker.is_none()));
        click(cx, "choose-0");
        click(cx, "load-models-0");
        assert_eq!(
            view.read_with(cx, |manager, _| manager.intelligence.models[0].models.len()),
            1500
        );
        let list = cx.debug_bounds("model-results").unwrap();
        let menu = cx.debug_bounds("model-picker").unwrap();
        assert!(menu.top() >= px(0.) && menu.bottom() <= px(480.));
        assert!(cx.debug_bounds("decision-model-0").is_some());
        assert!(cx.debug_bounds("decision-model-1499").is_none());
        let reload = cx.debug_bounds("load-models-0").unwrap();
        cx.simulate_event(ScrollWheelEvent {
            position: list.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(-600.))),
            ..Default::default()
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("decision-model-22").is_some());
        assert_eq!(cx.debug_bounds("choose-0").unwrap(), anchor);
        assert_eq!(cx.debug_bounds("load-models-0").unwrap(), reload);
        cx.simulate_keystrokes("enter");
        assert!(view.read_with(cx, |manager, _| manager.intelligence.model_picker.is_some()));
        assert!(Platform::preference_fields(provider.fields()).0.is_empty());
        let thumb = cx.debug_bounds("model-scroll-thumb").unwrap().center();
        let end = point(thumb.x, list.bottom());
        cx.simulate_mouse_down(thumb, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("decision-model-1499").unwrap().bottom() <= list.bottom());
        click(cx, "decision-model-1499");
        assert_eq!(
            Platform::preference_fields(provider.fields()).0,
            "provider/collection/model-1499"
        );
        assert!(view.read_with(cx, |manager, _| manager.intelligence.model_picker.is_none()));
        click(cx, "choose-0");
        let reopened_thumb = cx.debug_bounds("model-scroll-thumb").unwrap();
        assert!(reopened_thumb.bottom() >= list.bottom() - px(4.));
        cx.simulate_keystrokes("pageup");
        assert!(cx.debug_bounds("model-scroll-thumb").unwrap().top() < reopened_thumb.top());
        click(cx, "load-models-0");
        assert_eq!(
            view.read_with(cx, |manager, _| manager.intelligence.models[0].models.len()),
            1501
        );
        cx.simulate_input("MODEL-073");
        assert!(cx.debug_bounds("decision-model-730").is_some());
        cx.simulate_keystrokes("down enter");
        assert_eq!(
            Platform::preference_fields(provider.fields()).0,
            "provider/collection/model-0731"
        );
        click(cx, "choose-0");
        cx.simulate_input("missing");
        cx.simulate_keystrokes("enter");
        assert!(view.read_with(cx, |manager, _| manager.intelligence.model_picker.is_some()));
        cx.simulate_click(point(px(12.), px(12.)), Modifiers::none());
        cx.run_until_parked();
        assert!(view.read_with(cx, |manager, _| manager.intelligence.model_picker.is_none()));
        cx.simulate_resize(size(px(1040.), px(1080.)));
        cx.run_until_parked();
        click(cx, "choose-1");
        click(cx, "load-models-1");
        click(cx, "general-model-2");
        service.join().unwrap();
        assert_eq!(
            Platform::preference_fields(general.fields()).0,
            "provider/collection/model-0002"
        );
        click(cx, "generalModel.anthropic");
        assert!(view.read_with(cx, |manager, _| {
            manager.intelligence.models[1].models.is_empty()
        }));
        assert_eq!(
            Platform::preference_fields(provider.fields()).0,
            "provider/collection/model-0731"
        );
        Platform::clear_smoke_preferences();
    }
}
