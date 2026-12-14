use super::{
    SheetWindow, card_border_color, card_fill_color, secondary_text_color, tab_track_color,
};
use crate::sheet_state::{Choice, Period, Scope};
use gpui::{
    AnyElement, ClickEvent, Context, Corner, IntoElement, Pixels, Point, ScrollHandle, Window,
    anchored, deferred, div, point, prelude::*, px, rgb, rgba,
};
use wdrop_domain::{ItemKind, StorageMode, Zone, category_title};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Menu {
    Library,
    Kind,
    Category,
    Source,
    Time,
}

pub(super) struct Popup {
    menu: Menu,
    position: Point<Pixels>,
    entries: Vec<Entry>,
    cursor: Option<usize>,
    scroll: ScrollHandle,
}

struct Entry {
    title: String,
    count: Option<u64>,
    checked: bool,
    choice: Option<Choice>,
}

impl Entry {
    fn option(title: impl Into<String>, count: Option<u64>, checked: bool, choice: Choice) -> Self {
        Self {
            title: title.into(),
            count,
            checked,
            choice: Some(choice),
        }
    }

    fn section(title: &str) -> Self {
        Self {
            title: title.to_owned(),
            count: None,
            checked: false,
            choice: None,
        }
    }
}

pub(super) fn kind_key(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Image => "kind.image",
        ItemKind::Video => "kind.video",
        ItemKind::Audio => "kind.audio",
        ItemKind::Pdf => "kind.pdf",
        ItemKind::Document => "kind.document",
        ItemKind::Spreadsheet => "kind.spreadsheet",
        ItemKind::Presentation => "kind.presentation",
        ItemKind::Code => "kind.code",
        ItemKind::Archive => "kind.archive",
        ItemKind::Installer => "kind.installer",
        ItemKind::App => "kind.app",
        ItemKind::Folder => "kind.folder",
        ItemKind::Text => "kind.text",
        ItemKind::RichText => "kind.richText",
        ItemKind::Link => "kind.link",
        ItemKind::Color => "kind.color",
        ItemKind::File => "kind.file",
    }
}

pub(super) fn storage_key(storage: StorageMode) -> &'static str {
    match storage {
        StorageMode::Reference => "storage.reference",
        StorageMode::Copy => "storage.copy",
        StorageMode::Moved => "storage.cut",
    }
}

impl SheetWindow {
    pub(super) fn refresh_popup(&mut self) {
        if let Some(menu) = self.popup.as_ref().map(|popup| popup.menu) {
            let entries = self.menu_entries(menu);
            if let Some(popup) = &mut self.popup {
                let selected = popup
                    .cursor
                    .and_then(|index| popup.entries.get(index)?.choice.as_ref());
                popup.cursor = selected.and_then(|old| {
                    entries
                        .iter()
                        .position(|entry| entry.choice.as_ref() == Some(old))
                });
                popup.entries = entries;
            }
        }
    }
    pub(super) fn library_title(&self) -> &str {
        match self.browse.scope {
            Scope::Collection(id) => self
                .collections
                .iter()
                .find(|c| c.id == id)
                .map_or("", |c| &c.name),
            Scope::RecentlyDeleted => self.t("Recently Deleted"),
            _ => self.t("Library"),
        }
    }

    fn source_name(&self, id: &str, name: Option<&str>) -> String {
        if id == "com.apple.is-remote-clipboard" {
            self.t("Other Device").into()
        } else {
            name.unwrap_or(id).into()
        }
    }

    fn menu_entries(&self, menu: Menu) -> Vec<Entry> {
        let filter = &self.browse.filter;
        let facets = &self.facets;
        let mut entries = Vec::new();
        match menu {
            Menu::Library => {
                let view = |title: &str, scope, count| {
                    Entry::option(
                        title,
                        count,
                        self.browse.scope == scope,
                        Choice::View(scope),
                    )
                };
                entries.push(view(self.t("All"), Scope::Library, None));
                if !self.collections.is_empty() {
                    entries.push(Entry::section(self.t("Collections")));
                    entries.extend(
                        self.collections
                            .iter()
                            .map(|c| view(&c.name, Scope::Collection(c.id), Some(c.item_count))),
                    );
                }
                entries.push(view(
                    self.t("Recently Deleted"),
                    Scope::RecentlyDeleted,
                    None,
                ));
            }
            Menu::Kind => {
                entries.push(Entry::option(
                    self.t("All Types"),
                    None,
                    filter.kind.is_none() && filter.storage.is_none(),
                    Choice::AllTypes,
                ));
                entries.extend(facets.kinds.iter().map(|&(kind, count)| {
                    Entry::option(
                        self.t(kind_key(kind)),
                        Some(count),
                        filter.kind == Some(kind),
                        Choice::Kind(kind),
                    )
                }));
                if self.browse.scope.zone() != Zone::Clipboard && !facets.storages.is_empty() {
                    entries.push(Entry::section(self.t("filter.storage")));
                    entries.extend(facets.storages.iter().map(|&(mode, count)| {
                        Entry::option(
                            self.t(storage_key(mode)),
                            Some(count),
                            filter.storage == Some(mode),
                            Choice::Storage(mode),
                        )
                    }));
                }
            }
            Menu::Category => {
                entries.push(Entry::option(
                    self.t("All Categories"),
                    None,
                    filter.category.is_none(),
                    Choice::Category(None),
                ));
                entries.extend(facets.categories.iter().map(|(key, count)| {
                    Entry::option(
                        category_title(key, self.chinese),
                        Some(*count),
                        filter.category.as_ref() == Some(key),
                        Choice::Category(Some(key.clone())),
                    )
                }));
            }
            Menu::Source => {
                entries.push(Entry::option(
                    self.t("All Apps"),
                    None,
                    filter.source_app.is_none(),
                    Choice::Source(None),
                ));
                entries.extend(facets.source_apps.iter().map(|app| {
                    Entry::option(
                        self.source_name(&app.bundle_id, app.name.as_deref()),
                        Some(app.count),
                        filter.source_app.as_ref() == Some(&app.bundle_id),
                        Choice::Source(Some(app.bundle_id.clone())),
                    )
                }));
            }
            Menu::Time => {
                entries.push(Entry::option(
                    self.t("Any Time"),
                    None,
                    self.browse.period.is_none(),
                    Choice::Time(None),
                ));
                for period in [Period::Today, Period::Week, Period::Month] {
                    entries.push(Entry::option(
                        self.t(period.title()),
                        None,
                        self.browse.period == Some(period),
                        Choice::Time(Some(period)),
                    ));
                }
            }
        }
        entries
    }

    pub(super) fn toggle_menu(
        &mut self,
        menu: Menu,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        if self.popup.as_ref().is_some_and(|popup| popup.menu == menu) {
            self.popup = None;
        } else {
            window.focus(&self.focus_handle);
            self.popup = Some(Popup {
                menu,
                position: point(event.position().x + px(16.), px(62.)),
                entries: self.menu_entries(menu),
                cursor: None,
                scroll: ScrollHandle::new(),
            });
        }
        cx.notify();
    }

    pub(super) fn menu_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(popup) = &mut self.popup else { return };
        match key {
            "down" | "up" => {
                let count = popup.entries.len();
                let forward = key == "down";
                let mut index = popup.cursor.unwrap_or(if forward { count - 1 } else { 0 });
                loop {
                    index = if forward {
                        (index + 1) % count
                    } else {
                        (index + count - 1) % count
                    };
                    if popup.entries[index].choice.is_some() {
                        break;
                    }
                }
                popup.cursor = Some(index);
                popup.scroll.scroll_to_item(index);
            }
            "enter" | "return" | "space" => {
                if let Some(choice) = popup.cursor.and_then(|i| popup.entries[i].choice.clone()) {
                    self.choose(choice, cx);
                }
            }
            "escape" => self.popup = None,
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn filters(&self, dark: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let filter = &self.browse.filter;
        let mut controls = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .justify_end()
            .min_w_0();
        let kind = filter
            .kind
            .map(kind_key)
            .or_else(|| filter.storage.map(storage_key));
        let source = filter.source_app.as_ref().map(|id| {
            let name = self
                .facets
                .source_apps
                .iter()
                .find(|s| &s.bundle_id == id)
                .and_then(|s| s.name.as_deref());
            self.source_name(id, name)
        });
        let buttons = [
            (Menu::Kind, "Type", kind.map(|key| self.t(key).to_owned())),
            (
                Menu::Category,
                "Category",
                filter
                    .category
                    .as_ref()
                    .map(|key| category_title(key, self.chinese).to_owned()),
            ),
            (Menu::Source, "Source", source),
            (
                Menu::Time,
                "Time",
                self.browse.period.map(|p| self.t(p.title()).to_owned()),
            ),
        ];
        for (menu, key, selected) in buttons {
            if menu == Menu::Category && selected.is_none() && self.facets.categories.is_empty() {
                continue;
            }
            let active = selected.is_some();
            let title = selected.unwrap_or_else(|| self.t(key).to_owned());
            controls = controls.child(
                div()
                    .id(key)
                    .debug_selector(|| key.into())
                    .flex()
                    .items_center()
                    .min_w_0()
                    .rounded_full()
                    .px(px(9.))
                    .gap(px(3.))
                    .h(px(26.))
                    .text_size(px(12.5))
                    .text_color(secondary_text_color(dark))
                    .cursor_pointer()
                    .when(active, |el| {
                        el.bg(rgba(0x0a84ff24))
                            .text_color(rgb(0x0a84ff))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                    })
                    .when(!active, |el| el.hover(|s| s.bg(tab_track_color(dark))))
                    .on_click(cx.listener(move |this, event, window, cx| {
                        this.toggle_menu(menu, event, window, cx)
                    }))
                    .child(div().max_w(px(120.)).truncate().child(title))
                    .child(div().text_size(px(10.)).child("⌄")),
            );
        }
        controls
    }

    pub(super) fn popup_element(&self, dark: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let popup = self.popup.as_ref()?;
        let list = div()
            .id("sheet-menu")
            .debug_selector(|| "popup".into())
            .occlude()
            .flex()
            .flex_col()
            .w(px(246.))
            .max_h(px(self.layout.window_height() - 70.))
            .overflow_y_scroll()
            .track_scroll(&popup.scroll)
            .bg(card_fill_color(dark))
            .border_1()
            .border_color(card_border_color(dark))
            .rounded(px(10.))
            .shadow_lg()
            .p(px(5.))
            .text_size(px(13.))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.popup = None;
                cx.notify();
            }))
            .children(popup.entries.iter().enumerate().map(|(index, entry)| {
                let row = div()
                    .id(("menu-row", index))
                    .debug_selector(|| format!("menu-row-{index}"))
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .h(px(25.))
                    .px(px(6.))
                    .gap(px(5.))
                    .rounded(px(5.));
                let Some(choice) = entry.choice.clone() else {
                    return row
                        .text_size(px(11.))
                        .text_color(secondary_text_color(dark))
                        .child(entry.title.clone());
                };
                row.cursor_pointer()
                    .when(popup.cursor == Some(index), |el| {
                        el.bg(rgb(0x007aff)).text_color(rgb(0xffffff))
                    })
                    .hover(|s| s.bg(rgb(0x007aff)).text_color(rgb(0xffffff)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.choose(choice.clone(), cx);
                    }))
                    .child(div().w(px(13.)).child(if entry.checked { "✓" } else { "" }))
                    .child(div().flex_1().truncate().child(entry.title.clone()))
                    .when_some(entry.count, |el, count| el.child(count.to_string()))
            }));
        Some(
            deferred(
                anchored()
                    .anchor(Corner::TopRight)
                    .position(popup.position)
                    .snap_to_window_with_margin(px(6.))
                    .child(list),
            )
            .into_any_element(),
        )
    }
}
