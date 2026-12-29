use super::*;
use gpui::{Div, Stateful};
use sheet_state::Period;

fn category_chevron(expanded: bool, tint: u32) -> impl IntoElement {
    div()
        .size(px(12.))
        .flex()
        .items_center()
        .justify_center()
        .text_color(rgb(tint))
        .child(motion::chevron(expanded, 9., 90.))
}

impl ManagementWindow {
    pub(super) fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if self.handle_model_picker_key(key, window, cx) {
            return;
        }
        let focused = self.search_input.read(cx).focus_handle().is_focused(window);
        if self.text_prompt.is_some() {
            match key {
                "tab" => {
                    if let Some(prompt) = &self.text_prompt
                        && let Some((_, _, second)) = &prompt.secondary
                    {
                        let first = prompt.primary_input.input.read(cx).focus_handle();
                        let second = second.read(cx).focus_handle();
                        window.focus(if first.is_focused(window) {
                            second
                        } else {
                            first
                        });
                        window.prevent_default();
                    }
                }
                "escape" => {
                    self.resolve_text_prompt(false, cx);
                    window.focus(&self.focus);
                }
                "enter" | "return" => {
                    let multiline_focused = self.text_prompt.as_ref().is_some_and(|p| {
                        let input = p.primary_input.input.read(cx);
                        input.is_multiline() && input.focus_handle().is_focused(window)
                    });
                    if multiline_focused && !mods.secondary() {
                        return;
                    }
                    let composing = self.text_prompt.as_ref().is_some_and(|p| {
                        p.primary_input.input.read(cx).is_composing()
                            || p.secondary
                                .as_ref()
                                .is_some_and(|(_, _, s)| s.read(cx).is_composing())
                    });
                    if !composing {
                        self.resolve_text_prompt(true, cx);
                        window.focus(&self.focus);
                    }
                }
                _ => return,
            }
        } else if self.confirmation.is_some() {
            if key == "escape" {
                self.resolve_confirmation(false, cx);
            }
        } else if matches!(key, "enter" | "return") && self.submit_model_input(window, cx) {
            window.prevent_default();
        } else if let Some(index) = self.shortcut_recording {
            match key {
                "escape" => {
                    self.shortcut_recording = None;
                    cx.notify();
                }
                "backspace" | "delete" => self.clear_shortcut(index, cx),
                _ => self.submit_shortcut(index, Some(&event.keystroke), cx),
            }
        } else if mods.platform && key == "," {
            self.set_area(Area::Settings, cx);
            window.focus(&self.focus);
        } else if mods.platform && key == "w" {
            window.remove_window();
        } else if self.sidebar_focus.is_focused(window) && matches!(key, "up" | "down") {
            let sections = self.navigation();
            let mut rows = sections.iter().filter_map(|row| row.as_ref());
            if let Some(index) = rows.position(|s| *s == self.section) {
                let next = if key == "up" {
                    index.saturating_sub(1)
                } else {
                    index + 1
                };
                if let Some(next) = sections.iter().flatten().nth(next) {
                    self.set_section(next.clone(), cx);
                }
            }
        } else if self.area == Area::Settings
            && key == "tab"
            && !mods.platform
            && !mods.control
            && !mods.alt
        {
            if mods.shift {
                window.focus_prev();
            } else {
                window.focus_next();
            }
            cx.notify();
        } else if self.area == Area::Settings
            && key == "escape"
            && !self.sidebar_focus.is_focused(window)
        {
            window.focus(&self.sidebar_focus);
            cx.notify();
        } else if self.area != Area::Manage || self.search_input.read(cx).is_composing() {
            return;
        } else if mods.platform && key == "f" {
            window.focus(self.search_input.read(cx).focus_handle());
            self.search_input
                .update(cx, |input, cx| input.select_all_text(cx));
        } else if key == "escape" {
            if focused && !self.query.is_empty() {
                self.search_input
                    .update(cx, |input, cx| input.set_text("", cx));
            } else if focused {
                window.focus(&self.focus);
            } else {
                self.selected.clear();
                self.anchor = None;
                cx.notify();
            }
        } else if focused || mods.control || mods.alt || self.loading {
            return;
        } else if mods.platform && key == "a" {
            self.selected = self.rows.iter().map(|row| row.row_id).collect();
            cx.notify();
        } else if mods.platform && key == "c" {
            self.copy_items(self.selected_items(), false, cx);
        } else if matches!(key, "backspace" | "delete") {
            self.remove_selection(cx);
        } else if !mods.platform
            && self.selected.len() == 1
            && let Some(&id) = self.selected.iter().next()
        {
            match key {
                "space" => self.preview_item(id, cx),
                "enter" => self.open_item(id, cx),
                _ => return,
            }
        } else {
            return;
        }
        cx.stop_propagation();
    }

    // Non-selectable rows occupy space in the scroll view but are skipped by arrow keys.
    fn navigation(&self) -> Vec<Option<Section>> {
        let mut rows = Vec::new();
        if self.area == Area::Settings {
            for (_, pages) in SETTINGS_GROUPS {
                rows.push(None);
                rows.extend(pages.iter().map(|&page| Some(Section::Settings(page))));
            }
            return rows;
        }
        rows.extend([
            None,
            Some(Section::Library),
            Some(Section::RecentlyDeleted),
            None,
        ]);
        if self.collections.is_empty() {
            rows.push(None);
        }
        rows.extend(
            self.collections
                .iter()
                .map(|c| Some(Section::Collection(c.id))),
        );
        if !self.categories.is_empty() {
            rows.push(None);
            if self.categories_expanded {
                rows.extend(
                    self.categories
                        .iter()
                        .map(|(key, _)| Some(Section::Category(key.clone()))),
                );
            }
        }
        rows.extend([None, Some(Section::Clipboard)]);
        rows
    }

    pub(super) fn reveal_sidebar(&self) {
        if let Some(index) = self
            .navigation()
            .iter()
            .position(|s| s.as_ref() == Some(&self.section))
        {
            self.scroll.scroll_to_item(index);
        }
    }

    fn title(&self, section: &Section) -> String {
        match section {
            Section::Library => self.t("All Items"),
            Section::Collection(id) => self
                .collections
                .iter()
                .find(|c| c.id == *id)
                .map(|c| c.name.clone())
                .unwrap_or_default(),
            Section::Category(key) => intelligence::category_name(key, self.chinese),
            Section::RecentlyDeleted => self.t("Recently Deleted"),
            Section::Clipboard => self.t("Clipboard History"),
            Section::Settings(page) => page.title(self.chinese),
        }
    }

    pub(super) fn sidebar(
        &self,
        dark: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut rows = div()
            .id("management-sidebar-scroll")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .px(px(10.))
            .pb(px(12.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll);
        let header = |label: &str| {
            div()
                .h(px(34.))
                .flex_shrink_0()
                .flex()
                .items_end()
                .justify_between()
                .pb(px(4.))
                .pl(px(8.))
                .pr(px(4.))
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(secondary_text_color(dark))
                .child(self.t(label))
        };
        let accessory_tint = if dark { 0xaaaaac } else { 0x626269 };
        let accessory = |id: &'static str| {
            div()
                .id(id)
                .size(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .cursor_pointer()
                .hover(|el| el.bg(tab_track_color(dark)))
        };
        if self.area == Area::Manage {
            rows = rows
                .child(header("Library"))
                .child(self.sidebar_row(
                    Section::Library,
                    "archivebox",
                    self.counts.library,
                    dark,
                    cx,
                ))
                .child(self.sidebar_row(
                    Section::RecentlyDeleted,
                    "trash",
                    self.counts.recently_deleted,
                    dark,
                    cx,
                ))
                .child(header("Collections").when(self.writable, |el| {
                    el.child(
                        accessory("new-collection")
                            .child(symbol("plus", accessory_tint, 12.))
                            .on_click(cx.listener(|m, _, _, cx| m.edit_collection(None, cx))),
                    )
                }));
            for c in &self.collections {
                rows = rows.child(self.sidebar_row(
                    Section::Collection(c.id),
                    "folder.fill",
                    c.item_count,
                    dark,
                    cx,
                ));
            }
            if self.collections.is_empty() {
                rows = rows.child(
                    div()
                        .flex()
                        .h(px(30.))
                        .flex_shrink_0()
                        .px(px(8.))
                        .items_center()
                        .text_size(px(12.))
                        .text_color(secondary_text_color(dark))
                        .child(self.t("No Collections")),
                );
            }
            if !self.categories.is_empty() {
                rows = rows.child(
                    header("Categories").child(
                        accessory("expand-categories")
                            .child(category_chevron(self.categories_expanded, accessory_tint))
                            .on_click(cx.listener(|m, _, _, cx| {
                                m.categories_expanded = !m.categories_expanded;
                                Platform::set_preference_bool(
                                    "management.categoriesExpanded",
                                    m.categories_expanded,
                                );
                                cx.notify();
                            })),
                    ),
                );
                let expanded = motion::value(
                    window,
                    cx,
                    "category-rows",
                    self.categories_expanded as u8 as f32,
                    motion::SNAPPY,
                );
                if self.categories_expanded || expanded > 0. {
                    for (key, count) in &self.categories {
                        let row = self.sidebar_row(
                            Section::Category(key.clone()),
                            "tag",
                            *count,
                            dark,
                            cx,
                        );
                        rows = rows.child(
                            row.h(px(30. * expanded.max(0.)))
                                .mb(px(-2. * (1. - expanded)))
                                .overflow_hidden()
                                .opacity(expanded.clamp(0., 1.)),
                        );
                    }
                }
            }
            rows = rows.child(header("Clipboard")).child(self.sidebar_row(
                Section::Clipboard,
                "clock.arrow.circlepath",
                self.counts.clipboard,
                dark,
                cx,
            ));
        } else {
            for (group, pages) in SETTINGS_GROUPS {
                rows = rows.child(header(group));
                for &page in pages {
                    rows = rows.child(self.sidebar_row(
                        Section::Settings(page),
                        page.icon(),
                        0,
                        dark,
                        cx,
                    ));
                }
            }
        }
        let pill = motion::Pill::default();
        let mut picker = div()
            .id("management-area")
            .relative()
            .child(pill.background(rgb(if dark { 0x56565a } else { 0xffffff }), motion::SNAPPY))
            .flex()
            .gap(px(2.))
            .p(px(2.))
            .mx(px(10.))
            .mt(px(42.))
            .mb(px(6.))
            .flex_shrink_0()
            .rounded(px(9.))
            .bg(rgb(if dark { 0x353537 } else { 0xe4e4e7 }));
        for (area, icon, label) in [
            (Area::Manage, "square.grid.2x2", "Manage"),
            (Area::Settings, "slider.horizontal.3", "Settings"),
        ] {
            let active = self.area == area;
            let color = if active {
                primary_text_color(dark)
            } else {
                secondary_text_color(dark)
            };
            picker = picker.child(
                div()
                    .id(label)
                    .debug_selector(move || label.into())
                    .flex_1()
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .text_color(color)
                    .relative()
                    .when(active, |el| {
                        el.child(pill.anchor()).font_weight(FontWeight::MEDIUM)
                    })
                    .child(symbol(icon, if dark { 0xd8d8dd } else { 0x454549 }, 13.))
                    .child(self.t(label))
                    .on_click(cx.listener(move |m, _, window, cx| {
                        window.focus(&m.sidebar_focus);
                        m.set_area(area, cx);
                    })),
            );
        }
        div()
            .w(px(230.))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .track_focus(&self.sidebar_focus)
            .border_r_1()
            .border_color(card_border_color(dark))
            .bg(rgb(if dark { 0x29292c } else { 0xf0f0f2 }))
            .child(picker)
            .child(rows)
            .into_any_element()
    }

    fn sidebar_row(
        &self,
        section: Section,
        icon: &'static str,
        count: u64,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let active = self.section == section;
        let collection = match section {
            Section::Collection(id) => Some(id),
            _ => None,
        };
        let tint = collection
            .and_then(|id| self.collection_colors.get(&id))
            .map(|c| super::commands::folder_color(c))
            .unwrap_or(if dark { 0x0a84ff } else { 0x007aff });
        let name = format!("nav-{section:?}");
        div()
            .id(gpui::SharedString::from(name.clone()))
            .debug_selector(move || name.clone())
            .h(px(30.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(10.))
            .rounded(px(7.))
            .cursor_pointer()
            .text_size(px(13.))
            .relative()
            .child(motion::animate(
                "row-active",
                active as u8 as f32,
                motion::FADE,
                move |amount| {
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(7.))
                        .opacity(amount)
                        .bg(rgb(if dark { 0x29364f } else { 0xdce8fc }))
                },
            ))
            .when(active, |el| el.font_weight(FontWeight::MEDIUM))
            .when(!active, |el| el.feedback(tab_track_color(dark), 7.))
            .child(sized_symbol(
                icon,
                rgb(tint),
                16.,
                14.,
                SymbolWeight::Regular,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(self.title(&section)),
            )
            .when(count > 0 || collection.is_some(), |el| {
                el.child(
                    div()
                        .text_size(px(11.))
                        .text_color(secondary_text_color(dark))
                        .child(count.to_string()),
                )
            })
            .when_some(collection.filter(|_| self.writable), |el, id| {
                el.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |m, _, _, cx| m.collection_menu(id, cx)),
                )
            })
            .on_click(cx.listener(move |m, _, window, cx| {
                window.focus(&m.sidebar_focus);
                m.set_section(section.clone(), cx);
            }))
    }

    pub(super) fn empty_message(&self) -> String {
        if !self.query.trim().is_empty() {
            return self
                .t("No Results for “%@”")
                .replace("%@", self.query.trim());
        }
        if self.browse.filtered() {
            return self.t("No Matching Items");
        }
        self.t(match self.section {
            Section::Clipboard => "No Clipboard History Yet",
            Section::RecentlyDeleted => "No Recently Deleted Items",
            Section::Collection(_) => "This Collection Is Empty",
            _ => "Nothing Here Yet",
        })
    }
    pub(super) fn empty_panel(&self, message: &str, dark: bool) -> Div {
        let (icon, detail) = if self.error.is_some() {
            ("exclamationmark.triangle", "")
        } else if !self.query.trim().is_empty() {
            ("magnifyingglass", "")
        } else if self.browse.filtered() {
            (
                "line.3.horizontal.decrease.circle",
                "Try removing or changing a filter.",
            )
        } else {
            match self.section {
                Section::Clipboard => ("doc.on.clipboard", "Things you copy will appear here."),
                Section::RecentlyDeleted => (
                    "trash",
                    "Items deleted from the library stay here for 30 days.",
                ),
                Section::Collection(_) => {
                    ("folder", "Right-click a card and choose Add to Collection.")
                }
                _ => (
                    "archivebox",
                    "Select a card and press ⌘P to pin it to the library.",
                ),
            }
        };
        div()
            .size_full()
            .min_h(px(200.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .text_center()
            .text_color(secondary_text_color(dark))
            .child(symbol(icon, 0x919195, 38.))
            .child(
                div()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(primary_text_color(dark))
                    .child(message.to_owned()),
            )
            .child(self.t(detail))
    }

    pub(super) fn toolbar(&self, dark: bool, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let focused = self.search_input.read(cx).focus_handle().is_focused(window);
        let focus = motion::value(
            window,
            cx,
            "search-focus",
            focused as u8 as f32,
            motion::FADE,
        );
        let tint = if dark { 0xe3e3e8 } else { 0x37373c };
        let control = |id: &'static str, icon, active| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .size(px(24.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .bg(if active {
                    rgba(0x0a84ff31)
                } else {
                    tab_track_color(dark)
                })
                .feedback(rgba(0x88888838), 12.)
                .text_color(rgb(if active { 0x0a84ff } else { tint }))
                .child(control_symbol(icon, 11, SymbolWeight::Medium).w(px(16.)))
        };
        let menu_arrow = || control_symbol("chevron.down", 7, SymbolWeight::Bold).w(px(8.));
        let mut bar = div()
            .h(px(40.))
            .w_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(px(12.))
            .pr(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.title(&self.section))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()),
            );
        if self.writable && matches!(self.section, Section::Library | Section::Collection(_)) {
            bar = bar.child(
                control("New Text", "square.and.pencil", false)
                    .mr(px(8.))
                    .on_click(cx.listener(|m, _, _, cx| m.new_text(cx))),
            );
        }
        let filtered = self.browse.filtered();
        let filter_icon = if filtered {
            "line.3.horizontal.decrease.circle.fill"
        } else {
            "line.3.horizontal.decrease.circle"
        };
        bar = bar.child(
            control("Filter", filter_icon, filtered)
                .w(px(34.))
                .gap(px(2.))
                .child(menu_arrow())
                .on_click(cx.listener(|m, _, _, cx| m.filter_menu(cx))),
        );
        if self.layout == Layout::Grid {
            bar = bar.child(
                control("Sort By", "arrow.up.arrow.down", false)
                    .w(px(36.))
                    .gap(px(2.))
                    .child(menu_arrow())
                    .on_click(cx.listener(|m, _, _, cx| m.sort_menu(cx))),
            );
        }
        let pill = motion::Pill::default();
        let mut layouts = div()
            .id("management-layout")
            .relative()
            .child(pill.background(selected_tab_color(dark), motion::SNAPPY))
            .flex()
            .flex_shrink_0()
            .rounded_full()
            .bg(tab_track_color(dark))
            .p(px(2.));
        for (layout, label, name) in [
            (Layout::Grid, "Grid", "square.grid.2x2"),
            (Layout::List, "List", "list.bullet"),
        ] {
            layouts = layouts.child(
                control(label, name, false)
                    .w(px(23.))
                    .h(px(20.))
                    .relative()
                    .bg(rgba(0))
                    .when(self.layout == layout, |control| {
                        control.child(pill.anchor())
                    })
                    .on_click(cx.listener(move |m, _, _, cx| m.set_layout(layout, cx))),
            );
        }
        bar.child(layouts)
            .child(
                control("Preview Pane", "sidebar.trailing", self.shows_inspector)
                    .ml(px(6.))
                    .on_click(cx.listener(|m, _, _, cx| {
                        m.shows_inspector = !m.shows_inspector;
                        Platform::set_preference_bool(
                            "management.showsInspector",
                            m.shows_inspector,
                        );
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("management-search")
                    .border_1()
                    .border_color(motion::mix(rgba(0), rgba(0x0a84ff99), focus))
                    .w(px(210.))
                    .min_w(px(100.))
                    .h(px(24.))
                    .px(px(9.))
                    .ml(px(6.))
                    .gap(px(5.))
                    .flex()
                    .items_center()
                    .rounded_full()
                    .bg(tab_track_color(dark))
                    .cursor_text()
                    .text_size(px(12.))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|m, _, window, cx| {
                            window.focus(m.search_input.read(cx).focus_handle())
                        }),
                    )
                    .child(
                        div()
                            .text_color(secondary_text_color(dark))
                            .child(control_symbol("magnifyingglass", 11, SymbolWeight::Medium)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .min_w_0()
                            .overflow_hidden()
                            .child(self.search_input.clone()),
                    )
                    .when(!self.query.is_empty(), |el| {
                        el.child(
                            div()
                                .id("clear-manager-search")
                                .cursor_pointer()
                                .child(symbol("xmark.circle.fill", 0x929296, 13.))
                                .on_click(cx.listener(|m, _, _, cx| {
                                    m.search_input
                                        .update(cx, |input, cx| input.set_text("", cx))
                                })),
                        )
                    }),
            )
    }

    pub(super) fn set_layout(&mut self, layout: Layout, cx: &mut Context<Self>) {
        self.layout = layout;
        Platform::set_preference_string(
            Layout::key(self.section == Section::Clipboard),
            match layout {
                Layout::List => "list",
                Layout::Grid => "grid",
            },
        );
        self.reset_browser(true, cx);
        cx.notify();
    }

    fn sort_menu(&mut self, cx: &mut Context<Self>) {
        use QuerySortField::*;
        let date = if self.section == Section::RecentlyDeleted {
            "Date Deleted"
        } else {
            "Date Added"
        };
        let mut entries: Vec<_> = [
            (Title, "Name"),
            (Date, date),
            (Size, "Size"),
            (Kind, "Type"),
            (Category, "Category"),
            (Source, "Source"),
        ]
        .into_iter()
        .map(|(field, label)| {
            MenuEntry::Item(
                self.t(label),
                QuerySort { field, ..self.sort },
                self.sort.field == field,
            )
        })
        .collect();
        entries.push(MenuEntry::Separator);
        for (label, ascending) in [("Ascending", true), ("Descending", false)] {
            entries.push(MenuEntry::Item(
                self.t(label),
                QuerySort {
                    ascending,
                    ..self.sort
                },
                self.sort.ascending == ascending,
            ));
        }
        self.menu(entries, cx, |m, sort, cx| {
            m.sort = sort;
            m.restart_query(cx);
        });
    }

    fn filter_menu(&mut self, cx: &mut Context<Self>) {
        use MenuEntry::{Item, Separator, Submenu};
        use menus::{kind_key, storage_key};
        let f = &self.browse.filter;
        let mut kinds = vec![Item(
            self.t("All Types"),
            Some(Choice::AllTypes),
            f.kind.is_none() && f.storage.is_none(),
        )];
        kinds.extend(self.facets.kinds.iter().map(|&(kind, n)| {
            Item(
                format!("{}  {n}", self.t(kind_key(kind))),
                Some(Choice::Kind(kind)),
                f.kind == Some(kind),
            )
        }));
        if self.section != Section::Clipboard && !self.facets.storages.is_empty() {
            kinds.push(Separator);
            kinds.extend(self.facets.storages.iter().map(|&(mode, n)| {
                Item(
                    format!("{}  {n}", self.t(storage_key(mode))),
                    Some(Choice::Storage(mode)),
                    f.storage == Some(mode),
                )
            }));
        }
        let mut entries = vec![Submenu(self.t("Type"), kinds)];
        if !matches!(self.section, Section::Category(_))
            && (!self.facets.categories.is_empty() || f.category.is_some())
        {
            let mut cats = vec![Item(
                self.t("All Categories"),
                Some(Choice::Category(None)),
                f.category.is_none(),
            )];
            cats.extend(self.facets.categories.iter().map(|(key, n)| {
                Item(
                    format!("{}  {n}", intelligence::category_name(key, self.chinese)),
                    Some(Choice::Category(Some(key.clone()))),
                    f.category.as_ref() == Some(key),
                )
            }));
            entries.push(Submenu(self.t("Category"), cats));
        }
        let mut apps = vec![Item(
            self.t("All Apps"),
            Some(Choice::Source(None)),
            f.source_app.is_none(),
        )];
        apps.extend(self.facets.source_apps.iter().map(|app| {
            Item(
                format!("{}  {}", self.source_label(&app.bundle_id), app.count),
                Some(Choice::Source(Some(app.bundle_id.clone()))),
                f.source_app.as_ref() == Some(&app.bundle_id),
            )
        }));
        entries.push(Submenu(self.t("Source"), apps));
        let mut times = vec![Item(
            self.t("Any Time"),
            Some(Choice::Time(None)),
            self.browse.period.is_none(),
        )];
        times.extend([Period::Today, Period::Week, Period::Month].map(|period| {
            Item(
                self.t(period.title()),
                Some(Choice::Time(Some(period))),
                self.browse.period == Some(period),
            )
        }));
        entries.push(Submenu(self.t("Time"), times));
        if self.browse.filtered() {
            entries.extend([Separator, Item(self.t("Clear Filters"), None, false)]);
        }
        self.menu(entries, cx, Self::choose_filter);
    }

    fn source_label(&self, id: &str) -> String {
        if id == wdrop_domain::Item::OTHER_DEVICE_SOURCE {
            return self.t("Other Device");
        }
        self.facets
            .source_apps
            .iter()
            .find(|a| a.bundle_id == id)
            .and_then(|a| a.name.clone())
            .unwrap_or_else(|| id.to_string())
    }

    pub(super) fn choose_filter(&mut self, choice: Option<Choice>, cx: &mut Context<Self>) {
        if matches!(choice, Some(Choice::Time(_))) {
            self.filter_date = chrono::Local::now();
        }
        if let Some(choice) = choice {
            self.browse.choose(choice);
        } else {
            self.browse = Browse::new(self.browse.scope);
        }
        self.restart_query(cx);
    }

    pub(super) fn active_filters(
        &self,
        browse: &Browse,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let f = &browse.filter;
        let labels = [
            f.kind
                .map(|k| (self.t(menus::kind_key(k)), Choice::Kind(k))),
            f.storage
                .map(|s| (self.t(menus::storage_key(s)), Choice::Storage(s))),
            f.category.as_ref().map(|key| {
                (
                    intelligence::category_name(key, self.chinese),
                    Choice::Category(None),
                )
            }),
            f.source_app
                .as_ref()
                .map(|id| (self.source_label(id), Choice::Source(None))),
            browse
                .period
                .map(|period| (self.t(period.title()), Choice::Time(None))),
        ];
        let mut strip = div()
            .flex()
            .flex_shrink_0()
            .px(px(12.))
            .gap(px(6.))
            .h(px(30.))
            .items_center()
            .text_size(px(11.));
        for (index, label) in labels.into_iter().enumerate() {
            let Some((title, choice)) = label else {
                continue;
            };
            let chip = div()
                .id(("filter-chip", index))
                .rounded_full()
                .px(px(8.))
                .py(px(3.))
                .bg(rgba(0x0a84ff28))
                .min_w_0()
                .max_w(px(150.))
                .flex()
                .items_center()
                .gap(px(5.))
                .cursor_pointer()
                .child(motion::Label(title))
                .child(tinted_symbol("xmark", secondary_text_color(dark), 9.))
                .on_click(
                    cx.listener(move |m, _, _, cx| m.choose_filter(Some(choice.clone()), cx)),
                );
            strip = strip.child(motion::enter(
                ("filter-in", index),
                motion::FADE,
                move |amount| chip.opacity(amount).max_w(px(150. * amount)),
            ));
        }
        strip.child(
            div()
                .id("clear-filters")
                .flex_shrink_0()
                .cursor_pointer()
                .text_color(rgb(0x0a84ff))
                .child(self.t("Clear Filters"))
                .on_click(cx.listener(|m, _, _, cx| m.choose_filter(None, cx))),
        )
    }

    pub(super) fn status_bar(&self, dark: bool, cx: &mut Context<Self>) -> Div {
        let total = self.total.to_string();
        let has_more = self.total > self.rows.len() as u64;
        let status = if !self.selected.is_empty() || has_more {
            let (key, n) = if self.selected.is_empty() {
                ("Showing %lld of %lld items", self.rows.len())
            } else {
                ("%lld of %lld selected", self.selected.len())
            };
            let first = n.to_string();
            self.t(key)
                .replace("%1$lld", &first)
                .replace("%2$lld", &total)
                .replacen("%lld", &first, 1)
                .replace("%lld", &total)
        } else if self.chinese {
            format!("{total} 项")
        } else if self.total == 1 {
            "1 item".to_owned()
        } else {
            format!("{total} items")
        };
        div()
            .h(px(24.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .bg(tab_track_color(dark))
            .text_size(px(11.))
            .text_color(secondary_text_color(dark))
            .child(status)
            .when(has_more, |el| {
                el.child(
                    div()
                        .id("show-more")
                        .cursor_pointer()
                        .text_color(rgb(0x0a84ff))
                        .child(self.t("Show More"))
                        .on_click(cx.listener(|m, _, _, cx| m.show_more(cx))),
                )
            })
    }
}
