use super::*;
use gpui::{Div, Stateful};
use uuid::Uuid;
use wdrop_domain::StorageMode;
use wdrop_persistence::{PersistenceError, Representation};
use wdrop_platform::PasteRequest;

const COLORS: [(&str, u32); 10] = [
    ("red", 0xc93c37),
    ("orange", 0xb85a00),
    ("amber", 0x8f6d00),
    ("green", 0x2b7d4f),
    ("teal", 0x0e7c86),
    ("blue", 0x2b6cd4),
    ("indigo", 0x4f52c9),
    ("purple", 0x8445b5),
    ("pink", 0xc2357a),
    ("gray", 0x66666b),
];
pub(crate) fn folder_color(color: &str) -> u32 {
    COLORS
        .iter()
        .find(|(key, _)| *key == color)
        .map_or(0x2b6cd4, |(_, rgb)| *rgb)
}

enum Command {
    View,
    Open,
    Reveal,
    Copy,
    CopyPath,
    Delete,
    Rename,
    Edit,
    NewCollection,
    Recategorize,
    Change(ManagementAction),
}

enum CollectionCommand {
    Edit,
    Color(&'static str),
    Delete,
}

type Ids = Vec<(i64, Uuid)>;

impl ManagementWindow {
    pub(super) fn show_notice(&mut self, text: String, cx: &mut Context<Self>) {
        self.notice = Some(text);
        self.notice_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(3))
                .await;
            let _ = weak.update(cx, |m, cx| {
                m.notice = None;
                cx.notify();
            });
        }));
        cx.notify();
    }
    pub(super) fn selected_items(&self) -> Vec<ItemSummary> {
        self.rows
            .iter()
            .filter(|row| self.selected.contains(&row.row_id))
            .cloned()
            .collect()
    }
    fn ids(items: &[ItemSummary]) -> Option<Ids> {
        items
            .iter()
            .map(|item| Some((item.row_id, item.id?)))
            .collect()
    }

    fn write(
        &mut self,
        cx: &mut Context<Self>,
        update: impl FnOnce(&DatabaseWriter) -> Result<Option<Section>, PersistenceError>
        + Send
        + 'static,
    ) {
        if !self.writable || self.mutation_busy {
            return;
        }
        self.mutation_busy = true;
        let database = self.database.clone();
        let section = self.section.clone();
        let task = cx.background_spawn(async move {
            DatabaseWriter::open(&database).and_then(|db| update(&db))
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |m, cx| {
                m.mutation_busy = false;
                match result {
                    Ok(Some(next)) if m.section == section && m.section != next => {
                        m.set_section(next, cx)
                    }
                    Ok(_) => m.refresh(cx),
                    Err(error) => m.show_notice(error.to_string(), cx),
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn manage(
        &mut self,
        mut ids: Ids,
        action: ManagementAction,
        cx: &mut Context<Self>,
    ) {
        if ids.is_empty() || !self.writable || self.mutation_busy {
            return;
        }
        let convert =
            Platform::preference_bool(wdrop_domain::PreferenceKey::PIN_CONVERTS_REFERENCES, true);
        if !convert
            || !matches!(
                action,
                ManagementAction::Pin
                    | ManagementAction::AddToCollection(_)
                    | ManagementAction::AddToNewCollection(_)
            )
        {
            self.write(cx, move |db| db.manage(&ids, action).map(|_| None));
            return;
        }
        let threshold = Platform::preference_integer(
            wdrop_domain::PreferenceKey::LARGE_FILE_THRESHOLD_MB,
            1024,
        )
        .saturating_mul(1_048_576);
        let database = self.database.clone();
        let selected = ids.clone();
        let sizes = cx.background_spawn(async move {
            DatabaseWriter::open(&database)?.pin_confirmation_sizes(&selected, threshold)
        });
        let titles: HashMap<_, _> = self
            .rows
            .iter()
            .map(|item| {
                (
                    item.row_id,
                    if item.is_sensitive {
                        self.t("Sensitive content")
                    } else {
                        item.title.clone()
                    },
                )
            })
            .collect();
        let chinese = self.chinese;
        self.mutation_busy = true;
        cx.spawn(async move |weak,cx| {
            let mut convert:HashSet<_> = ids.iter().map(|(row,_)| *row).collect();
            let prompts = match sizes.await {
                Ok(prompts) => prompts,
                Err(error) => {
                    let _ = weak.update(cx,|m,cx| { m.mutation_busy = false; m.show_notice(error.to_string(),cx); });
                    return;
                }
            };
            for (row,bytes) in prompts {
                if !CAPABILITIES.native_dialogs.available() {
                    convert.remove(&row);
                    continue;
                }
                if weak.upgrade().is_none() { return; }
                let t = |key: &'static str| localized(key,chinese,false).to_owned();
                let size = cards::file_size(bytes,chinese);
                let name = titles.get(&row).map(String::as_str).unwrap_or("");
                let title = t("“%@” is %@").replace("%1$@",name).replace("%2$@",&size).replacen("%@",name,1).replace("%@",&size);
                let message = t("Copy it into the library? Keeping a reference uses no space, but the item won't open if the original is deleted or its disk is disconnected.");
                match Platform::confirm_file_copy(title,message,t("Copy (%@)").replace("%@",&size),t("Keep Reference"),t("Cancel")).await {
                    Some(true) => {}
                    Some(false) => { convert.remove(&row); }
                    None => ids.retain(|(id,_)| *id != row),
                }
            }
            let _ = weak.update(cx,|m,cx| {
                m.mutation_busy = false;
                if !ids.is_empty() {
                    m.write(cx,move |db|db.manage_with_copies(&ids,action,&convert).map(|_|None));
                }
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn remove_selection(&mut self, cx: &mut Context<Self>) {
        if !self.writable || self.mutation_busy || self.selected.is_empty() {
            return;
        }
        let Some(ids) = Self::ids(&self.selected_items()) else {
            return;
        };
        self.delete_items(ids, cx);
    }
    fn delete_items(&mut self, ids: Ids, cx: &mut Context<Self>) {
        if self.section == Section::RecentlyDeleted {
            let title = if ids.len() == 1 {
                self.t("Delete permanently?")
            } else {
                self.t("Delete %lld items permanently?")
                    .replace("%lld", &ids.len().to_string())
            };
            self.confirmation = Some(Confirmation {
                title,
                message: self.t("You can't undo this."),
                confirm_title: self.t("Delete Permanently"),
                action: ConfirmationAction::DeleteItems(ids),
            });
            cx.notify();
        } else {
            self.manage(ids, ManagementAction::Delete, cx);
        }
    }

    pub(super) fn new_text(&mut self, cx: &mut Context<Self>) {
        let collection = match self.section {
            Section::Collection(id) => Some(id),
            _ => None,
        };
        let title = self.t("New Text");
        self.open_text_prompt(
            text_prompt::Form {
                title,
                message: String::new(),
                primary: text_prompt::Field {
                    kind: text_prompt::FieldKind::Editor,
                    ..text_prompt::Field::text(self.t("Content"), String::new())
                },
                secondary: None,
                confirm: self.t("Save"),
            },
            Box::new(move |m, text, _, cx| {
                if !text.trim().is_empty() {
                    m.write(cx, move |db| db.add_text(&text, collection).map(|_| None));
                }
            }),
            cx,
        );
    }

    pub(super) fn edit_collection(&mut self, id: Option<Uuid>, cx: &mut Context<Self>) {
        self.prompt_collection(id, Vec::new(), cx);
    }
    fn prompt_collection(&mut self, id: Option<Uuid>, ids: Ids, cx: &mut Context<Self>) {
        let title = self.t(if id.is_some() {
            "Edit Collection"
        } else {
            "New Collection"
        });
        let initial = id
            .and_then(|id| self.collections.iter().find(|c| c.id == id))
            .map(|c| c.name.clone())
            .unwrap_or_default();
        let color = id
            .and_then(|id| self.collection_colors.get(&id))
            .cloned()
            .unwrap_or_else(|| "blue".into());
        let hint = self.t("Name");
        let confirm = self.t(if id.is_some() { "Save" } else { "Create" });
        self.open_text_prompt(
            text_prompt::Form {
                title,
                message: String::new(),
                primary: text_prompt::Field::text(hint, initial),
                secondary: None,
                confirm,
            },
            Box::new(move |m, name, _, cx| {
                if name.trim().is_empty() {
                    return;
                }
                if !ids.is_empty() {
                    m.manage(ids, ManagementAction::AddToNewCollection(name), cx);
                    return;
                }
                m.write(cx, move |db| {
                    if let Some(id) = id {
                        db.update_collection(id, name.trim(), &color)?;
                        return Ok(None);
                    }
                    let id = db.create_collection(name.trim())?;
                    Ok(Some(Section::Collection(id)))
                });
            }),
            cx,
        );
    }
    pub(super) fn delete_collection(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.write(cx, move |db| db.delete_collection(id).map(|_| None));
    }
    pub(super) fn collection_menu(&mut self, id: Uuid, cx: &mut Context<Self>) {
        use MenuEntry::{Item, Separator, Submenu};
        let colors = COLORS
            .into_iter()
            .map(|(key, _)| {
                Item(
                    self.t(&format!("collection.color.{key}")),
                    CollectionCommand::Color(key),
                    self.collection_colors.get(&id).is_some_and(|c| c == key),
                )
            })
            .collect();
        let mut menu = vec![Item(
            self.t("Edit Collection"),
            CollectionCommand::Edit,
            false,
        )];
        menu.extend([
            Submenu(self.t("kind.single.color"), colors),
            Separator,
            Item(
                self.t("Delete Collection"),
                CollectionCommand::Delete,
                false,
            ),
        ]);
        self.menu(menu, cx, move |m, choice, cx| {
            let Some(collection) = m.collections.iter().find(|c| c.id == id) else {
                return;
            };
            let name = collection.name.clone();
            match choice {
                CollectionCommand::Edit => m.edit_collection(Some(id), cx),
                CollectionCommand::Color(color) => m.write(cx, move |db| {
                    db.update_collection(id, &name, color).map(|_| None)
                }),
                CollectionCommand::Delete => {
                    m.confirmation = Some(Confirmation {
                        title: m.t("Delete “%@”?").replace("%@", &name),
                        message: m.t("The items in this collection stay in the library."),
                        confirm_title: m.t("Delete"),
                        action: ConfirmationAction::DeleteCollection(id),
                    });
                    cx.notify();
                }
            }
        });
    }

    fn collections_menu(&self) -> Vec<MenuEntry<Command>> {
        let mut entries = vec![MenuEntry::Item(
            self.t("New Collection"),
            Command::NewCollection,
            false,
        )];
        entries.extend(
            self.collections
                .iter()
                .filter(|c| self.section != Section::Collection(c.id))
                .map(|c| {
                    MenuEntry::Item(
                        c.name.clone(),
                        Command::Change(ManagementAction::AddToCollection(c.id)),
                        false,
                    )
                }),
        );
        entries
    }
    fn categories_menu(&self, items: &[ItemSummary]) -> Vec<MenuEntry<Command>> {
        let mut entries = vec![
            MenuEntry::Item(
                self.t("None"),
                Command::Change(ManagementAction::SetCategory(None)),
                items.iter().all(|i| i.category.is_none()),
            ),
            MenuEntry::Separator,
        ];
        entries.extend(
            intelligence::selectable_categories()
                .into_iter()
                .map(|key| {
                    let title = intelligence::category_name(&key, self.chinese);
                    let checked = items.iter().all(|i| i.category.as_ref() == Some(&key));
                    MenuEntry::Item(
                        title,
                        Command::Change(ManagementAction::SetCategory(Some(key))),
                        checked,
                    )
                }),
        );
        entries
    }
    pub(super) fn item_menu(&mut self, row_id: i64, _window: &mut Window, cx: &mut Context<Self>) {
        let items = if self.selected.contains(&row_id) {
            self.selected_items()
        } else {
            self.rows
                .iter()
                .find(|row| row.row_id == row_id)
                .cloned()
                .into_iter()
                .collect()
        };
        let Some(first) = items.first() else {
            return;
        };
        use MenuEntry::{Item, Separator, Submenu};
        let entry = |key: &str, command| Item(self.t(key), command, false);
        let mut menu = Vec::new();
        let single = items.len() == 1;
        if single {
            menu.push(entry("View Item", Command::View));
        }
        if self.section == Section::RecentlyDeleted {
            if self.writable {
                menu.extend([
                    entry("Restore", Command::Change(ManagementAction::Restore)),
                    Separator,
                    entry("Delete Permanently", Command::Delete),
                ]);
            }
        } else {
            if single && (first.is_file || first.kind == "link") {
                menu.push(entry("Open", Command::Open));
            }
            if single && first.storage == StorageMode::Reference {
                menu.push(entry(platform::reveal_label(self.chinese), Command::Reveal));
            }
            menu.push(entry("Copy", Command::Copy));
            if items
                .iter()
                .all(|item| item.storage == StorageMode::Reference)
            {
                menu.push(entry("Copy Path", Command::CopyPath));
            }
            if self.writable {
                menu.push(Separator);
                if self.section == Section::Clipboard {
                    menu.push(entry(
                        "Pin to Library",
                        Command::Change(ManagementAction::Pin),
                    ));
                }
                let collections = self.collections_menu();
                if !collections.is_empty() {
                    menu.push(Submenu(self.t("Add to Collection"), collections));
                }
                if let Section::Collection(id) = self.section {
                    menu.push(entry(
                        "Remove",
                        Command::Change(ManagementAction::RemoveFromCollection(id)),
                    ));
                }
                menu.push(Submenu(self.t("Category"), self.categories_menu(&items)));
                if intelligence::is_enabled()
                    && items.iter().any(|i| !i.is_sensitive && i.kind != "image")
                {
                    menu.push(entry("Recategorize", Command::Recategorize));
                }
                if single {
                    if matches!(first.kind.as_str(), "text" | "color" | "link") && !first.is_file {
                        menu.push(entry("Edit", Command::Edit));
                    }
                    menu.push(entry("Rename", Command::Rename));
                    if self.section == Section::Clipboard {
                        menu.push(entry(
                            if first.is_sensitive {
                                "Not Sensitive"
                            } else {
                                "Mark as Sensitive"
                            },
                            Command::Change(ManagementAction::SetSensitive(!first.is_sensitive)),
                        ));
                    }
                }
                menu.push(Separator);
                menu.push(entry(
                    if self.section == Section::Clipboard {
                        "Delete"
                    } else {
                        "Move to Recently Deleted"
                    },
                    Command::Delete,
                ));
            }
        }
        if !menu.is_empty() {
            self.menu(menu, cx, move |m, action, cx| m.execute(action, items, cx));
        }
    }
    fn execute(&mut self, action: Command, items: Vec<ItemSummary>, cx: &mut Context<Self>) {
        let Some(first) = items.first() else { return };
        if !self
            .rows
            .iter()
            .any(|row| row.row_id == first.row_id && row.id == first.id)
        {
            return;
        }
        let Some(ids) = Self::ids(&items) else {
            self.show_notice(self.t("Unavailable"), cx);
            return;
        };
        match action {
            Command::View => self.preview_item(first.row_id, cx),
            Command::Open => self.open_item(first.row_id, cx),
            Command::Reveal => self.open_files(first.clone(), true, cx),
            Command::Copy => self.copy_items(items, false, cx),
            Command::CopyPath => self.copy_items(items, true, cx),
            Command::Change(action) => self.manage(ids, action, cx),
            Command::Delete => self.delete_items(ids, cx),
            Command::NewCollection => self.prompt_collection(None, ids, cx),
            Command::Recategorize => self.recategorize_items(&items, cx),
            Command::Rename => {
                let title = self.t("Rename");
                let old = first.title.clone();
                let hint = self.t("Name");
                self.open_text_prompt(
                    text_prompt::Form {
                        title,
                        message: String::new(),
                        primary: text_prompt::Field::text(hint, old),
                        secondary: None,
                        confirm: self.t("Rename"),
                    },
                    Box::new(move |m, value, _, cx| {
                        if !value.trim().is_empty() {
                            m.manage(ids, ManagementAction::Rename(value), cx);
                        }
                    }),
                    cx,
                );
            }
            Command::Edit => self.edit_item(first.clone(), ids, cx),
        }
    }

    fn recategorize_items(&mut self, items: &[ItemSummary], cx: &mut Context<Self>) {
        let uuids: Vec<Uuid> = items.iter().filter_map(|i| i.id).collect();
        if uuids.is_empty() {
            return;
        }
        let db = self.database.clone();
        let epoch = intelligence::classification_epoch();
        cx.spawn(async move |weak, cx| {
            let result = cx.background_spawn(async move {
                SelectionPlan::prepare(&db, &uuids, epoch)
            }).await;
            let _ = weak.update(cx, |manager, cx| {
                let plan = match result {
                    Ok(plan) if manager.writable && plan.current() => plan,
                    Ok(_) => return,
                    Err(error) => return manager.show_notice(error.to_string(), cx),
                };
                if plan.has_manual {
                    manager.confirmation = Some(Confirmation {
                        title: manager.t("Replace Manual Categories?"),
                        message: manager.t("These items include categories you set yourself. New results will replace them."),
                        confirm_title: manager.t("Recategorize"),
                        action: ConfirmationAction::ReplaceManualCategories(plan),
                    });
                    cx.notify();
                } else {
                    manager.enqueue_recategorize(plan, false, cx);
                }
            });
        }).detach();
    }

    pub(super) fn enqueue_recategorize(
        &mut self,
        plan: SelectionPlan,
        include_manual: bool,
        cx: &mut Context<Self>,
    ) {
        let db = self.database.clone();
        cx.spawn(async move |weak, cx| {
            let res = cx
                .background_spawn(async move {
                    intelligence::recategorize_selection(&db, &plan, include_manual)
                })
                .await;
            let _ = weak.update(cx, |m, cx| match res {
                Ok(n) => {
                    m.show_notice(m.t("Queued %lld items").replace("%lld", &n.to_string()), cx);
                    m.refresh(cx);
                }
                Err(err) => m.show_notice(err.to_string(), cx),
            });
        })
        .detach();
    }

    pub(super) fn copy_items(
        &mut self,
        items: Vec<ItemSummary>,
        paths_only: bool,
        cx: &mut Context<Self>,
    ) {
        if items.is_empty() || self.section == Section::RecentlyDeleted {
            return;
        }
        let db = self.database.clone();
        let outbox = self.outbox();
        let board = cx
            .try_global::<Runtime>()
            .and_then(|r| r.0.read_with(cx, |s, _| s.pasteboard.clone()).ok())
            .flatten();
        let pending = PasteRequest::prepare(board);
        let share = !paths_only && self.writable && crate::lan::enabled(&db, cx);
        let read = cx.background_spawn(async move {
            let export = loading::reader(&db)?.clipboard_export(&items, false, &outbox)?;
            let copy = if share {
                wdrop_lan::Command::from_export(&items, &export)
            } else {
                None
            };
            Ok::<_, PersistenceError>((export, copy))
        });
        self.export_task = Some(cx.spawn(async move |weak, cx| {
            let result = read.await;
            let _ = weak.update(cx, |m, cx| {
                let Ok((export, copy)) = result else {
                    m.show_notice(m.t("Unavailable"), cx);
                    return;
                };
                let mut formats = export.formats;
                if paths_only {
                    let paths: Vec<_> = formats
                        .iter()
                        .filter_map(|f| {
                            url::Url::parse(std::str::from_utf8(&f.data).ok()?)
                                .ok()?
                                .to_file_path()
                                .ok()
                        })
                        .map(|path| path.display().to_string())
                        .collect();
                    if paths.is_empty() {
                        m.show_notice(m.t("Unavailable"), cx);
                        return;
                    }
                    formats = vec![Representation::plain_text(&paths.join("\n"))];
                }
                if let Err(error) = pending.write(&formats) {
                    m.show_notice(error, cx);
                    return;
                }
                if m.writable {
                    crate::lan::copied(&m.database, copy, cx);
                    let db = m.database.clone();
                    cx.background_spawn(async move {
                        if let Err(error) = DatabaseWriter::open(&db)
                            .and_then(|db| db.mark_used(&export.included, false, Utc::now()))
                        {
                            eprintln!("Cannot update use history: {error}");
                        }
                    })
                    .detach();
                }
                m.show_notice(m.t("Copied to the clipboard"), cx);
            });
        }));
    }

    pub(super) fn action_button<F>(&self, title: String, dark: bool, click: F) -> Div
    where
        F: Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    {
        div()
            .h(px(28.))
            .px(px(12.))
            .flex()
            .items_center()
            .rounded(px(7.))
            .cursor_pointer()
            .bg(rgb(if dark { 0x454549 } else { 0xe9e9ec }))
            .text_size(px(12.))
            .child(title)
            .on_mouse_down(MouseButton::Left, click)
    }
    pub(super) fn selection_bar(&self, count: usize, dark: bool, cx: &mut Context<Self>) -> Div {
        let button = |id: &'static str, name: &'static str| -> Stateful<Div> {
            let color = if id == "Delete" || id == "Delete Permanently" {
                0xff453a
            } else if dark {
                0xdddddf
            } else {
                0x323237
            };
            let (points, weight) = if id == "Clear Selection" {
                (10., SymbolWeight::Bold)
            } else {
                (12.5, SymbolWeight::Medium)
            };
            div()
                .id(id)
                .debug_selector(move || id.into())
                .h(px(26.))
                .min_w(px(27.))
                .rounded_full()
                .flex()
                .justify_center()
                .items_center()
                .cursor_pointer()
                .feedback(tab_track_color(dark), 13.)
                .tooltip(management_settings::controls::help(self.t(id), dark))
                .child(sized_symbol(name, rgb(color), 15., points, weight))
        };
        let mut bar = div()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .px(px(12.))
            .py(px(5.))
            .rounded_full()
            .shadow_md()
            .border_1()
            .border_color(card_border_color(dark))
            .bg(rgb(if dark { 0x39393c } else { 0xf5f5f7 }))
            .child(
                div().text_size(px(12.)).text_color(rgb(0x0a84ff)).child(
                    self.t("%lld items selected")
                        .replace("%lld", &count.to_string()),
                ),
            );
        let deleted = self.section == Section::RecentlyDeleted;
        if self.selected.len() == 1
            && let Some(&id) = self.selected.iter().next()
        {
            bar = bar.child(
                button("View Item", "eye")
                    .on_click(cx.listener(move |m, _, _, cx| m.preview_item(id, cx))),
            );
        }
        if deleted && self.writable {
            bar = bar.child(
                button("Restore", "arrow.uturn.backward").on_click(cx.listener(|m, _, _, cx| {
                    m.execute(
                        Command::Change(ManagementAction::Restore),
                        m.selected_items(),
                        cx,
                    );
                })),
            );
        } else if !deleted {
            bar =
                bar.child(button("Copy", "doc.on.doc").on_click(
                    cx.listener(|m, _, _, cx| m.copy_items(m.selected_items(), false, cx)),
                ));
            if self.writable {
                if self.section == Section::Clipboard {
                    bar = bar.child(button("Pin to Library", "pin").on_click(cx.listener(
                        |m, _, _, cx| {
                            m.execute(
                                Command::Change(ManagementAction::Pin),
                                m.selected_items(),
                                cx,
                            )
                        },
                    )));
                }
                if let Section::Collection(id) = self.section {
                    bar = bar.child(button("Remove", "folder.badge.minus").on_click(cx.listener(
                        move |m, _, _, cx| {
                            m.execute(
                                Command::Change(ManagementAction::RemoveFromCollection(id)),
                                m.selected_items(),
                                cx,
                            )
                        },
                    )));
                }
                for (id, icon) in [
                    ("Add to Collection", "folder.badge.plus"),
                    ("Category", "tag"),
                ] {
                    bar = bar.child(button(id, icon).on_click(cx.listener(move |m, _, _, cx| {
                        let items = m.selected_items();
                        let entries = if id == "Category" {
                            m.categories_menu(&items)
                        } else {
                            m.collections_menu()
                        };
                        m.menu(entries, cx, move |m, command, cx| {
                            m.execute(command, items, cx)
                        });
                    })));
                }
            }
        }
        if self.writable {
            bar = bar.child(
                button(
                    if deleted {
                        "Delete Permanently"
                    } else {
                        "Delete"
                    },
                    "trash",
                )
                .on_click(cx.listener(|m, _, _, cx| m.remove_selection(cx))),
            );
        }
        bar = bar.child(
            button("Clear Selection", "xmark").on_click(cx.listener(|m, _, _, cx| {
                m.selected.clear();
                m.anchor = None;
                cx.notify();
            })),
        );
        div()
            .flex()
            .justify_center()
            .flex_shrink_0()
            .pb(px(12.))
            .child(bar)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        Modifiers, ScrollDelta, ScrollWheelEvent, TestAppContext, VisualTestContext, point,
    };

    fn open_manager<'a>(
        database: PathBuf,
        cx: &'a mut TestAppContext,
    ) -> (Entity<ManagementWindow>, &'a mut VisualTestContext) {
        cx.update(TextInput::bind_keys);
        let (manager, cx) = cx.add_window_view(|window, cx| {
            ManagementWindow::new(database, true, false, Destination::Manage, window, cx)
        });
        cx.simulate_resize(size(px(960.), px(640.)));
        cx.run_until_parked();
        (manager, cx)
    }

    #[gpui::test]
    fn new_text_prompt_is_multiline_and_saves_on_secondary_enter(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        drop(DatabaseWriter::open(&database).unwrap());
        let (manager, cx) = open_manager(database.clone(), cx);

        manager.update(cx, |manager, cx| manager.new_text(cx));
        cx.run_until_parked();
        let input_focus = manager.read_with(cx, |manager, cx| {
            let prompt = manager.text_prompt.as_ref().expect("new text prompt");
            let input = prompt.form.primary_input().read(cx);
            assert!(input.is_multiline());
            let bounds = input.painted_bounds().expect("multiline input painted");
            assert!(bounds.size.height > px(150.), "{bounds:?}");
            input.focus_handle().clone()
        });
        cx.update(|window, _| assert!(input_focus.is_focused(window)));

        cx.simulate_input("First line");
        cx.simulate_keystrokes("enter");
        cx.simulate_input("Second line");
        cx.simulate_keystrokes("up");
        cx.simulate_input("!");
        manager.read_with(cx, |manager, cx| {
            let prompt = manager.text_prompt.as_ref().expect("prompt stays open");
            assert_eq!(
                prompt.form.primary_input().read(cx).text(),
                "First line!\nSecond line"
            );
        });

        cx.simulate_keystrokes("secondary-enter");
        cx.run_until_parked();
        cx.run_until_parked();
        manager.read_with(cx, |manager, _| {
            assert!(manager.text_prompt.is_none());
            assert!(!manager.mutation_busy);
        });
        let connection = rusqlite::Connection::open(&database).unwrap();
        let text: String = connection
            .query_row(
                "SELECT searchText FROM item WHERE zone = 'library'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(text, "First line!\nSecond line");
    }

    #[gpui::test]
    fn rename_prompt_uses_single_line_gpui_input_and_submits_with_enter(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        let row_id = DatabaseWriter::open(&database)
            .unwrap()
            .add_text("Old title", None)
            .unwrap();
        let (manager, cx) = open_manager(database.clone(), cx);
        let item = manager.read_with(cx, |manager, _| {
            manager
                .rows
                .iter()
                .find(|item| item.row_id == row_id)
                .cloned()
                .expect("row loaded")
        });

        cx.update(|window, cx| {
            let focus = manager.read(cx).sidebar_focus.clone();
            window.focus(&focus);
        });
        manager.update(cx, |manager, cx| {
            manager.execute(Command::Rename, vec![item], cx)
        });
        cx.run_until_parked();
        manager.read_with(cx, |manager, cx| {
            let prompt = manager.text_prompt.as_ref().expect("rename prompt");
            assert!(!prompt.form.primary_input().read(cx).is_multiline());
        });

        cx.simulate_keystrokes("secondary-a backspace enter");
        let confirm = cx.debug_bounds("prompt-confirm").unwrap().center();
        cx.simulate_click(confirm, Modifiers::none());
        manager.read_with(cx, |manager, cx| {
            let form = &manager.text_prompt.as_ref().unwrap().form;
            assert!(form.primary_input().read(cx).text().is_empty());
            assert!(!form.can_confirm(cx));
        });
        cx.simulate_input("Renamed title");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.run_until_parked();
        manager.read_with(cx, |manager, _| {
            assert!(manager.text_prompt.is_none());
            assert!(!manager.mutation_busy);
        });
        cx.update(|window, cx| assert!(manager.read(cx).sidebar_focus.is_focused(window)));
        let connection = rusqlite::Connection::open(&database).unwrap();
        let title: String = connection
            .query_row("SELECT title FROM item WHERE rowID = ?1", [row_id], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(title, "Renamed title");
    }

    #[gpui::test]
    fn text_prompt_scrolls_without_moving_the_caret(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        drop(DatabaseWriter::open(&database).unwrap());
        let (manager, cx) = open_manager(database, cx);
        manager.update(cx, |manager, cx| manager.new_text(cx));
        cx.run_until_parked();
        let input = manager.read_with(cx, |manager, _| {
            manager
                .text_prompt
                .as_ref()
                .unwrap()
                .form
                .primary_input()
                .clone()
        });
        let text = "First line\n".to_string() + &"More lines\n".repeat(30);
        input.update(cx, |input, cx| input.set_text(&text, cx));
        cx.run_until_parked();
        let bounds = input.read_with(cx, |input, _| input.painted_bounds().unwrap());
        let origin = bounds.origin + point(px(1.), px(6.));
        cx.simulate_event(ScrollWheelEvent {
            position: origin,
            delta: ScrollDelta::Pixels(point(px(0.), px(1000.))),
            ..Default::default()
        });
        cx.run_until_parked();
        cx.simulate_click(origin, Modifiers::none());
        cx.simulate_input("!");
        input.read_with(cx, |input, _| {
            assert!(input.text().starts_with("!First line"))
        });
    }
}
