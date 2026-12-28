use super::actions::{StorageAction, TextTransform};
use super::{
    CAPABILITIES, SheetWindow, card_border_color, card_fill_color, platform, secondary_text_color,
    tab_track_color,
};
use crate::motion::{self, Feedback};
use crate::sheet_state::{Choice, Period, Scope};
use gpui::{
    AnyElement, ClickEvent, Context, Corner, IntoElement, Pixels, Point, ScrollHandle, Window,
    anchored, deferred, div, point, prelude::*, px, rgb,
};
use wdrop_domain::{ItemKind, StorageMode, Zone};
use wdrop_persistence::ManagementAction;
use wdrop_platform::{MenuEntry, Platform};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Menu {
    Library,
    Kind,
    Category,
    Source,
    Time,
    Cards,
    Collections,
    Categories,
    Transforms,
    Storage,
}

impl Menu {
    fn is_card_menu(self) -> bool {
        matches!(
            self,
            Self::Cards | Self::Collections | Self::Categories | Self::Transforms | Self::Storage
        )
    }
}

#[derive(Clone, PartialEq)]
enum Command {
    Browse(Choice),
    Submenu(Menu),
    Change(ManagementAction),
    Paste(bool),
    Transform(TextTransform),
    Copy,
    Preview,
    Edit(bool),
    NewCollection,
    Recategorize,
    Open,
    Reveal,
    CopyPaths,
    File(StorageAction),
}

pub(super) struct Popup {
    menu: Menu,
    position: Point<Pixels>,
    entries: Vec<Entry>,
    cursor: Option<usize>,
    scroll: ScrollHandle,
}

#[cfg(test)]
impl Popup {
    pub(super) fn selectable_titles(&self) -> impl Iterator<Item = &str> {
        self.entries
            .iter()
            .filter(|entry| entry.choice.is_some())
            .map(|entry| entry.title.as_str())
    }
}

struct Entry {
    title: String,
    count: Option<u64>,
    checked: bool,
    choice: Option<Command>,
}

impl Entry {
    fn option(title: impl Into<String>, count: Option<u64>, checked: bool, choice: Choice) -> Self {
        Self {
            title: title.into(),
            count,
            checked,
            choice: Some(Command::Browse(choice)),
        }
    }

    fn command(title: impl Into<String>, command: Command) -> Self {
        Self {
            title: title.into(),
            count: None,
            checked: false,
            choice: Some(command),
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
        if id == wdrop_domain::Item::OTHER_DEVICE_SOURCE {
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
            Menu::Cards
            | Menu::Collections
            | Menu::Categories
            | Menu::Transforms
            | Menu::Storage => {
                return self.card_entries(menu);
            }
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
                        crate::management::category_name(key, self.chinese),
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

    fn card_entries(&self, menu: Menu) -> Vec<Entry> {
        use Command::*;
        use ManagementAction as Action;
        let cards = self.selected_cards();
        let Some(item) = cards.first() else {
            return vec![];
        };
        let single = cards.len() == 1;
        let mut entries = vec![];
        let label = |one, many| {
            self.t(if single { one } else { many })
                .replace("%lld", &cards.len().to_string())
        };
        match menu {
            Menu::Storage => {
                let mut add = |key, action| entries.push(Entry::command(self.t(key), File(action)));
                let title = match item.storage {
                    StorageMode::Reference => {
                        if item.id.is_some_and(|id| self.missing_files.contains(&id)) {
                            add("Relocate", StorageAction::Relocate);
                        } else {
                            add("Convert to Copy", StorageAction::Convert);
                            add("Move into Library", StorageAction::Move);
                        }
                        "Current: Reference, location only"
                    }
                    StorageMode::Copy => {
                        add("Export To", StorageAction::Export);
                        "Current: Copy, a separate copy"
                    }
                    StorageMode::Moved => {
                        if self.expanded.is_none() {
                            add("Put Back", StorageAction::PutBack);
                        }
                        add("Export To", StorageAction::Export);
                        "Current: Moved into wdrop"
                    }
                };
                entries.insert(0, Entry::section(self.t(title)));
                return entries;
            }
            Menu::Transforms => {
                return TextTransform::MENU
                    .into_iter()
                    .map(|(title, action)| Entry::command(self.t(title), Transform(action)))
                    .collect();
            }
            Menu::Collections => {
                for c in &self.collections {
                    if self.browse.scope != Scope::Collection(c.id) {
                        entries.push(Entry::command(
                            &c.name,
                            Change(Action::AddToCollection(c.id)),
                        ));
                    }
                }
                if CAPABILITIES.native_dialogs.available() {
                    entries.push(Entry::command(self.t("New Collection"), NewCollection));
                }
                return entries;
            }
            Menu::Categories => {
                let category = |name: String, key: Option<String>| {
                    let checked = cards.iter().all(|c| c.category == key);
                    Entry {
                        checked,
                        ..Entry::command(name, Change(Action::SetCategory(key)))
                    }
                };
                entries.push(category(self.t("None").to_owned(), None));
                for id in crate::management::selectable_categories() {
                    let display = crate::management::category_name(&id, self.chinese);
                    entries.push(category(display, Some(id)));
                }
                return entries;
            }
            _ => {}
        }
        let library = self.browse.scope.zone() == Zone::Library;
        if self.browse.scope == Scope::RecentlyDeleted {
            if self.writable {
                entries.push(Entry::command(
                    label("Restore", "Restore %lld Items"),
                    Change(Action::Restore),
                ));
            }
            if single {
                entries.push(Entry::command(self.t("View Item"), Preview));
            }
            if self.writable && CAPABILITIES.native_dialogs.available() {
                entries.push(Entry::command(
                    label("Delete Permanently", "Delete %lld Items Permanently"),
                    Change(Action::DeletePermanently),
                ));
            }
            return entries;
        }
        entries.push(Entry::command(
            label("Paste", "Paste %lld Items"),
            Paste(false),
        ));
        if single && item.kind == "richText" {
            entries.push(Entry::command(self.t("Paste as Plain Text"), Paste(true)));
        }
        entries.push(Entry::command(label("Copy", "Copy %lld Items"), Copy));
        if single {
            entries.push(Entry::command(self.t("View Item"), Preview));
            if item.is_file || item.kind == "link" {
                entries.push(Entry::command(self.t("Open"), Open));
            }
            if item.storage == StorageMode::Reference {
                entries.push(Entry::command(
                    self.t(platform::reveal_label(self.chinese)),
                    Reveal,
                ));
            }
        }
        if cards.iter().all(|i| i.storage == StorageMode::Reference) {
            entries.push(Entry::command(
                label("Copy Path", "Copy %lld Paths"),
                CopyPaths,
            ));
        }
        if single && !item.is_file && matches!(item.kind.as_str(), "text" | "link" | "richText") {
            entries.push(Entry::command(
                self.t("Transform Text"),
                Submenu(Menu::Transforms),
            ));
        }
        if self.writable {
            if !library {
                entries.push(Entry::command(
                    label("Pin to Library", "Pin %lld Items to Library"),
                    Change(Action::Pin),
                ));
            }
            if self.expanded.is_none()
                && (CAPABILITIES.native_dialogs.available() || !self.collections.is_empty())
            {
                entries.push(Entry::command(
                    self.t("Add to Collection"),
                    Submenu(Menu::Collections),
                ));
                if let Scope::Collection(id) = self.browse.scope {
                    entries.push(Entry::command(
                        self.t("Remove from “%@”")
                            .replace("%@", self.library_title()),
                        Change(Action::RemoveFromCollection(id)),
                    ));
                }
            }
            if single {
                if CAPABILITIES.native_dialogs.available() {
                    if !item.is_file
                        && self.browse.scope != Scope::Shelf
                        && matches!(item.kind.as_str(), "text" | "link" | "richText" | "color")
                    {
                        entries.push(Entry::command(self.t("Edit"), Edit(false)));
                    }
                    entries.push(Entry::command(self.t("Rename"), Edit(true)));
                }
                if item.is_file {
                    entries.push(Entry::command(self.t("Storage"), Submenu(Menu::Storage)));
                }
                entries.push(Entry::command(
                    self.t("Category"),
                    Submenu(Menu::Categories),
                ));
                if !item.is_file {
                    entries.push(Entry::command(
                        self.t(if item.is_sensitive {
                            "Not Sensitive"
                        } else {
                            "Mark as Sensitive"
                        }),
                        Change(Action::SetSensitive(!item.is_sensitive)),
                    ));
                }
            }
            if crate::management::classification_enabled()
                && cards
                    .iter()
                    .any(|item| !item.is_sensitive && item.kind != "image")
            {
                entries.push(Entry::command(self.t("Recategorize"), Recategorize));
            }
            entries.push(Entry::command(
                if library {
                    label(
                        "Move to Recently Deleted",
                        "Move %lld Items to Recently Deleted",
                    )
                } else {
                    label("Delete", "Delete %lld Items")
                },
                Change(Action::Delete),
            ));
        }
        entries
    }

    pub(super) fn target_card(&mut self, id: i64, window: &mut Window) -> bool {
        if self.loading || self.dialog_task.is_some() {
            return false;
        }
        let Some(index) = self.items().iter().position(|i| i.row_id == id) else {
            return false;
        };
        self.stack_task = None;
        if !self.selection.ordered.contains(&index) {
            self.selection.select(index);
        }
        window.focus(&self.focus_handle);
        true
    }

    pub(super) fn card_menu(
        &mut self,
        id: i64,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.target_card(id, window) {
            return;
        }
        cx.stop_propagation();
        let Some(index) = self.items().iter().position(|item| item.row_id == id) else {
            return;
        };
        let Some(bounds) = self.scroll.bounds_for_item(index) else {
            return;
        };
        let anchor = point(position.x, bounds.center().y);
        self.hovered = None;
        self.show_card_menu(Menu::Cards, anchor);
        cx.notify();

        // The menu extends above the Sheet. AppKit can track it outside the window.
        if self.native
            && let Some(popup) = &self.popup
        {
            let Some(screen) = Platform::menu_anchor(window, anchor) else {
                self.popup = None;
                return;
            };
            let entries = self.native_card_entries(&popup.entries);
            let targets = self.selection.ordered.clone();
            let target_ids: Vec<_> = targets
                .iter()
                .filter_map(|&i| self.items().get(i))
                .map(|item| (item.row_id, item.id))
                .collect();
            cx.spawn_in(window, async move |weak, cx| {
                let selected = Platform::popup_above(entries, screen).await;
                let _ = weak.update_in(cx, |sheet, window, cx| {
                    if !sheet.shown {
                        return;
                    }
                    if let Some(command) = selected {
                        let resolved: Vec<_> = target_ids
                            .iter()
                            .filter_map(|(row_id, id)| {
                                sheet
                                    .items()
                                    .iter()
                                    .find(|item| item.row_id == *row_id && item.id == *id)
                                    .cloned()
                            })
                            .collect();
                        if !resolved.is_empty() {
                            sheet.popup = None;
                            sheet.invoke_for(command, Some(resolved), window, cx);
                        }
                    } else {
                        sheet.close_card_menu();
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn native_card_entries(&self, entries: &[Entry]) -> Vec<MenuEntry<Command>> {
        entries
            .iter()
            .map(|entry| match &entry.choice {
                Some(Command::Submenu(menu)) => MenuEntry::Submenu(
                    entry.title.clone(),
                    self.native_card_entries(&self.card_entries(*menu)),
                ),
                Some(command) => {
                    MenuEntry::Item(entry.title.clone(), command.clone(), entry.checked)
                }
                None => MenuEntry::Section(entry.title.clone()),
            })
            .collect()
    }

    fn show_card_menu(&mut self, menu: Menu, position: Point<Pixels>) {
        let entries = self.card_entries(menu);
        self.popup = (!entries.is_empty()).then(|| Popup {
            menu,
            position,
            entries,
            cursor: None,
            scroll: ScrollHandle::new(),
        });
    }

    pub(super) fn close_card_menu(&mut self) {
        if self.popup.as_ref().is_some_and(|p| p.menu.is_card_menu()) {
            self.popup = None;
        }
    }

    fn invoke(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        let Some(popup) = self.popup.take() else {
            return;
        };
        self.run_command(command, None, popup.position, window, cx);
    }

    fn invoke_for(
        &mut self,
        command: Command,
        targets: Option<Vec<wdrop_persistence::ItemSummary>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = self
            .popup
            .take()
            .map_or_else(|| point(px(0.), px(0.)), |popup| popup.position);
        self.run_command(command, targets, position, window, cx);
    }

    fn run_command(
        &mut self,
        command: Command,
        targets: Option<Vec<wdrop_persistence::ItemSummary>>,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(items) = &targets {
            let indices: Vec<usize> = items
                .iter()
                .filter_map(|target| {
                    self.items()
                        .iter()
                        .position(|item| item.row_id == target.row_id && item.id == target.id)
                })
                .collect();
            if indices.is_empty() {
                cx.notify();
                return;
            }
            self.selection.select(indices[0]);
            for &index in &indices[1..] {
                self.selection.click(index, true, false);
            }
        }
        match command {
            Command::Browse(choice) => self.choose(choice, cx),
            Command::Submenu(menu) => self.show_card_menu(menu, position),
            Command::Transform(transform) => self.paste_transformed(transform, window, cx),
            Command::Paste(plain) => self.export_selection(None, true, plain, window, cx),
            Command::Copy => match targets {
                Some(items) => self.export_menu_items(items, false, window, cx),
                None => self.export_selection(None, false, false, window, cx),
            },
            Command::Change(action) => self.change_cards(action, window, cx),
            Command::Preview => {
                if self.quick_look.is_none() {
                    self.toggle_preview(cx);
                }
            }
            Command::Edit(rename) => self.edit_card(rename, window, cx),
            Command::NewCollection => self.new_collection(window, cx),
            Command::Recategorize => self.recategorize_selected_cards(window, cx),
            Command::File(action) => self.storage_action(action, window, cx),
            Command::Open => self.open_card(false, window, cx),
            Command::Reveal => self.open_card(true, window, cx),
            Command::CopyPaths => match targets {
                Some(items) => self.copy_paths_for(items, window, cx),
                None => self.copy_paths(window, cx),
            },
        }
        cx.notify();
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

    pub(super) fn menu_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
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
            "left" if popup.menu != Menu::Cards => {
                if matches!(
                    popup.menu,
                    Menu::Collections | Menu::Categories | Menu::Transforms | Menu::Storage
                ) {
                    let position = popup.position;
                    self.show_card_menu(Menu::Cards, position);
                }
            }
            "enter" | "return" | "space" | "right" => {
                if let Some(choice) = popup.cursor.and_then(|i| popup.entries[i].choice.clone()) {
                    if key != "right" || matches!(choice, Command::Submenu(_)) {
                        self.invoke(choice, window, cx);
                    }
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
                    .map(|key| crate::management::category_name(key, self.chinese)),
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
            let open = self.popup.as_ref().is_some_and(|popup| popup.menu == menu);
            let accent = rgb(if dark { 0x0a84ff } else { 0x007aff });
            let title = selected.unwrap_or_else(|| self.t(key).to_owned());
            controls = controls.child(
                div()
                    .id(key)
                    .debug_selector(|| key.into())
                    .relative()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .rounded_full()
                    .h(px(26.))
                    .cursor_pointer()
                    .when(!active, |el| el.feedback(tab_track_color(dark), 13.))
                    .on_click(cx.listener(move |this, event, window, cx| {
                        this.toggle_menu(menu, event, window, cx)
                    }))
                    .child(motion::animate(
                        "filter",
                        active as u8 as f32,
                        motion::FADE,
                        move |amount| {
                            let mut fill = accent;
                            fill.a = 0.14 * amount;
                            div()
                                .flex()
                                .min_w_0()
                                .items_center()
                                .rounded_full()
                                .h_full()
                                .gap(px(3.))
                                .px(px(9.))
                                .bg(fill)
                                .text_size(px(12.5))
                                .text_color(motion::mix(secondary_text_color(dark), accent, amount))
                                .when(active, |el| el.font_weight(gpui::FontWeight::SEMIBOLD))
                                .child(
                                    div()
                                        .max_w(px(120.))
                                        .min_w_0()
                                        .truncate()
                                        .child(motion::Label(title)),
                                )
                                .child(motion::chevron(open, 8., 180.))
                        },
                    )),
            );
        }
        controls
    }

    pub(super) fn popup_element(&self, dark: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let popup = self.popup.as_ref()?;
        let card = popup.menu.is_card_menu();
        if card && self.native {
            return None;
        }
        let (corner, max_height) = if card {
            (Corner::BottomLeft, popup.position.y - px(6.))
        } else {
            (Corner::TopRight, px(self.layout.window_height() - 70.))
        };
        let list = div()
            .id("sheet-menu")
            .debug_selector(|| "popup".into())
            .occlude()
            .flex()
            .flex_col()
            .w(px(246.))
            .max_h(max_height)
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
                let submenu = matches!(choice, Command::Submenu(_));
                let tint = if popup.cursor == Some(index) {
                    rgb(0xffffff)
                } else {
                    super::primary_text_color(dark)
                };
                row.cursor_pointer()
                    .when(popup.cursor == Some(index), |el| {
                        el.bg(rgb(0x007aff)).text_color(rgb(0xffffff))
                    })
                    .hover(|s| s.bg(rgb(0x007aff)).text_color(rgb(0xffffff)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.invoke(choice.clone(), window, cx);
                    }))
                    .child(div().w(px(13.)).when(entry.checked, |el| {
                        el.child(super::tinted_symbol("checkmark", tint, 12.))
                    }))
                    .child(div().flex_1().truncate().child(entry.title.clone()))
                    .when(submenu, |el| {
                        el.child(super::tinted_symbol("chevron.right", tint, 9.))
                    })
                    .when_some(entry.count, |el, count| el.child(count.to_string()))
            }));
        Some(
            deferred(
                anchored()
                    .anchor(corner)
                    .position(popup.position)
                    .snap_to_window_with_margin(px(6.))
                    .child(motion::enter(
                        ("popup", popup.menu as usize),
                        motion::HOVER,
                        move |amount| {
                            list.opacity(amount)
                                .w(px(246. - motion::distance(5. * (1. - amount))))
                        },
                    )),
            )
            .into_any_element(),
        )
    }
}
