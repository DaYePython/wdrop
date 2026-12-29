use super::*;
use crate::card_media::MediaTarget;
use gpui::{MouseButton, ObjectFit, RenderImage, img};
use std::sync::Arc;
use uuid::Uuid;
use wdrop_persistence::StorageUsage;

impl Form<'_, '_> {
    pub(super) fn bytes(&self, count: i64) -> String {
        cards::file_size(count, self.manager.chinese)
    }

    pub(super) fn usage_error(&self, message: &str) -> AnyElement {
        let retry = self.action(
            button(
                "reload-usage",
                if self.manager.chinese {
                    "重试"
                } else {
                    "Try Again"
                },
                self.dark,
            ),
            !self.manager.storage_busy(),
            |manager, _, cx| manager.reload_usage(cx),
        );
        self.labeled(
            "exclamationmark.triangle",
            "Something went wrong. Please try again.",
            Some(message),
            retry,
        )
    }

    pub(super) fn storage(&self) -> Vec<AnyElement> {
        let mut sections = vec![self.data_controls()];
        if let Some(error) = self.manager.storage_error() {
            sections.push(self.section("", vec![self.usage_error(error)]));
        }
        let Some(usage) = self.manager.storage_usage() else {
            if self.manager.storage_error().is_none() {
                sections.push(
                    div()
                        .pt(px(40.))
                        .text_center()
                        .text_color(secondary_text_color(self.dark))
                        .child(if self.manager.chinese {
                            "正在计算…"
                        } else {
                            "Calculating…"
                        })
                        .into_any_element(),
                );
            }
            return sections;
        };
        sections.push(group("", vec![self.disk_summary(usage)], None,
            self.footer("Clipboard history is saved in the database. Copies cloned on the same disk may take up less space than shown."), self.dark));
        sections.push(self.suggestions(usage));
        sections.push(self.usage_rows("By Area", "area", &usage.areas));
        if !usage.kinds.is_empty() {
            sections.push(self.usage_rows("By Type", "kind", &usage.kinds));
        }
        if !usage.largest.is_empty() {
            sections.push(self.largest_items(usage));
        }
        sections
    }

    fn data_controls(&self) -> AnyElement {
        let root = self
            .manager
            .settings_database()
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));
        let active = self.cx.try_global::<crate::storage::ActiveStore>();
        let idle = !self.manager.storage_busy();
        let writable = self.manager.can_write() && idle;
        let open = self.action(
            button("open-data", self.t("Open Folder"), self.dark),
            true,
            |manager, _, cx| {
                if let Some(root) = manager.settings_database().parent() {
                    cx.open_with_system(root);
                }
            },
        );
        let change = self.action(
            button("change-data", self.t("Change…"), self.dark),
            writable,
            |manager, _, cx| {
                manager.pick_storage_path(true, cx);
            },
        );
        let using_default = active.is_some_and(|state| state.locations.installed == root);
        let reset = self.action(
            button("default-data", self.t("Use Default"), self.dark),
            writable && !using_default,
            |manager, _, cx| {
                manager.change_folder(None, cx);
            },
        );
        let mut rows = vec![self.labeled(
            "folder",
            "Data Folder",
            Some(&root.display().to_string()),
            open,
        )];
        if self.manager.can_write() {
            let mut actions = div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .child(change)
                .child(reset);
            if active.is_some_and(|state| state.previous.is_some()) {
                actions = actions.child(self.action(
                    button("previous-data", self.t("Previous Library…"), self.dark),
                    writable,
                    |manager, _, cx| manager.previous_library(cx),
                ));
            }
            rows.push(actions.into_any_element());
        }
        let encrypted = self.manager.transfer.encrypted;
        let toggle = self.action(
            switch("encrypt-backup", encrypted),
            idle,
            |manager, _, cx| {
                manager.transfer.encrypted = !manager.transfer.encrypted;
                cx.notify();
            },
        );
        rows.push(self.labeled("lock", "Encrypt with Passphrase", None, toggle));
        let export = self.action(
            button("export-backup", self.t("Export Data…"), self.dark),
            idle,
            |manager, _, cx| manager.export_backup(cx),
        );
        let import = self.action(
            button("import-backup", self.t("Import Data…"), self.dark),
            writable,
            |manager, _, cx| manager.pick_storage_path(false, cx),
        );
        rows.push(self.labeled(
            "archivebox",
            "Library Backup",
            None,
            div().flex().gap(px(8.)).child(export).child(import),
        ));
        if let Some(message) = self
            .manager
            .transfer
            .progress
            .clone()
            .or_else(|| active.and_then(|state| state.notice).map(|key| self.t(key)))
        {
            let cancel = self.manager.transfer.cancel.clone().map(|cancel| {
                self.action(
                    button("cancel-transfer", self.t("Cancel"), self.dark),
                    true,
                    move |_, _, _| cancel.cancel(),
                )
            });
            rows.push(row(&message, None, div().children(cancel), self.dark));
        }
        group("", rows, None, self.footer("Includes clipboard history, Shelf, Library, collections, Recently Deleted and stored files. External files are saved as references."), self.dark)
    }

    fn disk_summary(&self, usage: &StorageUsage) -> AnyElement {
        let parts = [
            ("Database", usage.database, accent(self.dark)),
            (
                "Library Files",
                usage.content,
                rgb(if self.dark { 0x7d7aff } else { 0x5856d6 }),
            ),
            ("Cache", usage.cache, rgb(0x8e8e93)),
        ];
        let total = parts
            .iter()
            .fold(0_i64, |sum, (_, bytes, _)| sum.saturating_add(*bytes));
        let mut bar = div()
            .flex()
            .w_full()
            .h(px(10.))
            .rounded_full()
            .bg(card_border_color(self.dark))
            .gap(px(2.))
            .overflow_hidden();
        let mut legend = div()
            .flex()
            .flex_wrap()
            .gap_x(px(16.))
            .gap_y(px(4.))
            .text_size(px(12.));
        for (key, bytes, color) in parts {
            if bytes > 0 && total > 0 {
                let fraction = bytes as f32 / total as f32;
                bar = bar.child(motion::animate(
                    key,
                    fraction,
                    motion::SCROLL,
                    move |width| {
                        div()
                            .rounded_full()
                            .h_full()
                            .min_w(px(10.))
                            .w(gpui::relative(width))
                            .bg(color)
                    },
                ));
            }
            legend = legend.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(div().size(px(8.)).rounded(px(2.5)).bg(color))
                    .child(self.t(key))
                    .child(
                        div()
                            .text_color(secondary_text_color(self.dark))
                            .child(self.bytes(bytes)),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .py(px(5.))
            .child(
                div()
                    .text_size(px(30.))
                    .line_height(px(36.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.bytes(total)),
            )
            .child(bar)
            .child(legend)
            .into_any_element()
    }

    fn usage_rows(&self, title: &str, prefix: &str, buckets: &[(String, u64, i64)]) -> AnyElement {
        let largest = buckets
            .iter()
            .map(|(_, _, size)| *size)
            .max()
            .unwrap_or_default();
        let rows = buckets
            .iter()
            .map(|(key, count, bytes)| {
                let label = self.t(&format!("{prefix}.{key}"));
                let count = self.item_count("^[%lld item](inflect: true)", *count);
                let bar = div()
                    .w(px(96.))
                    .h(px(6.))
                    .rounded_full()
                    .bg(card_border_color(self.dark))
                    .when(*bytes > 0 && largest > 0, |bar| {
                        let width = (96. * *bytes as f32 / largest as f32).max(6.);
                        let id = gpui::SharedString::from(format!("{prefix}-{key}"));
                        let tint = accent(self.dark);
                        bar.child(motion::animate(id, width, motion::SCROLL, move |width| {
                            div().h_full().w(px(width)).rounded_full().bg(tint)
                        }))
                    });
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(icons::tile(icon_name(key), self.dark))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .gap_x(px(6.))
                            .items_center()
                            .child(label)
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(secondary_text_color(self.dark))
                                    .child(count),
                            ),
                    )
                    .child(bar)
                    .child(div().min_w(px(72.)).text_right().child(self.bytes(*bytes)))
                    .into_any_element()
            })
            .collect();
        self.section(title, rows)
    }

    fn item_count(&self, key: &str, count: u64) -> String {
        self.t(key)
            .replace(
                "^[%lld item](inflect: true)",
                if count == 1 {
                    "%lld item"
                } else {
                    "%lld items"
                },
            )
            .replace("%1$lld", &count.to_string())
            .replace("%lld", &count.to_string())
    }

    fn suggestions(&self, usage: &StorageUsage) -> AnyElement {
        let mut rows = Vec::new();
        if let Some((_, count, bytes)) = usage
            .areas
            .iter()
            .find(|(area, _, _)| area == "recentlyDeleted")
            && *count > 0
        {
            let detail = self.item_count("^[%lld item](inflect: true) · %@. Items are deleted permanently after the time set in Settings.", *count);
            rows.push(self.suggestion(
                "trash",
                "Recently Deleted",
                detail,
                *bytes,
                "Empty",
                StorageAction::EmptyRecentlyDeleted,
            ));
        }
        if usage.idle_count > 0 {
            let detail = self.item_count(
                "^[%lld item](inflect: true) not used in the last day · %@",
                usage.idle_count,
            );
            rows.push(self.suggestion(
                "tray",
                "Idle Shelf Items",
                detail,
                usage.idle_bytes,
                "Remove",
                StorageAction::RemoveIdleShelf,
            ));
        }
        if usage.clearable_cache > 0 {
            let detail = self.t("%@ of thumbnails and expired exports. Active exports are kept, and thumbnails rebuild automatically.");
            rows.push(self.suggestion(
                "sparkles",
                "Cache",
                detail,
                usage.clearable_cache,
                "Clear Cache",
                StorageAction::ClearCache,
            ));
        }
        if rows.is_empty() {
            rows.push(
                div()
                    .debug_selector(|| "nothing-to-clean".into())
                    .child(self.labeled("checkmark", "Nothing to clean up", None, div()))
                    .into_any_element(),
            );
        }
        let rules = self
            .redirect(
                "cleanup-rules",
                "Change Cleanup Rules",
                SettingsPage::ShelfAndLibrary,
            )
            .text_color(accent(self.dark))
            .border_0()
            .bg(gpui::transparent_black())
            .px(px(0.));
        group(
            &self.t("Suggestions"),
            rows,
            Some(rules.into_any_element()),
            None,
            self.dark,
        )
    }

    fn suggestion(
        &self,
        icon: &'static str,
        title: &'static str,
        detail: String,
        bytes: i64,
        label: &str,
        action: StorageAction,
    ) -> AnyElement {
        let size = self.bytes(bytes);
        let detail = detail.replace("%2$@", &size).replace("%@", &size);
        let button = self.action(
            button(title, self.t(label), self.dark),
            self.manager.can_write() && !self.manager.storage_busy(),
            move |manager, _, cx| manager.run_storage_action(action, cx),
        );
        self.labeled(icon, title, Some(&detail), button)
    }

    fn largest_items(&self, usage: &StorageUsage) -> AnyElement {
        let rows = usage
            .largest
            .iter()
            .enumerate()
            .map(|(index, (title, bytes))| {
                let identity = usage.largest_ids.get(index).copied().flatten();
                let title = if title == "Sensitive content" {
                    self.t("Sensitive content")
                } else {
                    title.clone()
                };
                let row = div()
                    .debug_selector(move || format!("largest-item-{index}"))
                    .flex()
                    .items_center()
                    .gap(px(10.));
                let Some((row_id, id, deleted)) = identity else {
                    return row
                        .child(icons::tile("doc", self.dark))
                        .child(div().flex_1().min_w_0().truncate().child(title))
                        .child(self.bytes(*bytes))
                        .into_any_element();
                };
                let item = ItemLabel {
                    row_id,
                    id,
                    deleted,
                    title,
                    database: self.manager.settings_database().to_owned(),
                    dark: self.dark,
                    chinese: self.manager.chinese,
                };
                let secondary = if self.dark { 0xa6a6aa } else { 0x76767a };
                row.id(id)
                    .group("largest-row")
                    .cursor_pointer()
                    .tooltip(controls::help(self.t("View Item"), self.dark))
                    .child(item)
                    .when(deleted && self.manager.can_write(), |row| {
                        row.child(
                            self.action(
                                button(("restore-storage", index), self.t("Restore"), self.dark)
                                    .occlude(),
                                !self.manager.storage_busy(),
                                move |manager, _, cx| {
                                    cx.stop_propagation();
                                    manager.restore_storage_item(row_id, id, cx);
                                },
                            ),
                        )
                    })
                    .child(
                        div()
                            .opacity(0.)
                            .group_hover("largest-row", |el| el.opacity(1.))
                            .child(symbol("eye", secondary, 14.)),
                    )
                    .child(self.bytes(*bytes))
                    .on_click(
                        self.cx
                            .listener(move |manager, event: &gpui::ClickEvent, _, cx| {
                                if event.modifiers().control {
                                    manager.storage_item_menu(index, cx);
                                } else {
                                    manager.preview_storage_item(index, cx);
                                }
                            }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        self.cx.listener(move |manager, _, _, cx| {
                            manager.storage_item_menu(index, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .into_any_element()
            })
            .collect();
        self.section("Largest Items", rows)
    }
}

fn icon_name(key: &str) -> &'static str {
    match key {
        "clipboard" => "doc.on.clipboard",
        "shelf" => "tray",
        "library" | "archive" => "archivebox",
        "recentlyDeleted" => "trash",
        "image" => "photo",
        "video" => "film",
        "audio" => "waveform",
        "pdf" => "doc.richtext",
        "document" => "doc.text",
        "spreadsheet" => "tablecells",
        "presentation" => "rectangle.on.rectangle",
        "code" => "chevron.left.forwardslash.chevron.right",
        "installer" => "shippingbox",
        "app" => "app",
        "folder" => "folder",
        "text" => "text.alignleft",
        "richText" => "textformat",
        "link" => "link",
        "color" => "paintpalette",
        _ => "doc",
    }
}

#[derive(gpui::IntoElement)]
struct ItemLabel {
    row_id: i64,
    id: Uuid,
    deleted: bool,
    title: String,
    database: PathBuf,
    dark: bool,
    chinese: bool,
}

#[derive(Default)]
struct ItemDetail {
    kind: String,
    area: Option<String>,
    image: Option<Arc<RenderImage>>,
}

impl ItemDetail {
    fn read(database: &std::path::Path, row: i64, id: Uuid) -> Option<Self> {
        let db = rusqlite::Connection::open_with_flags(
            database,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .ok()?;
        let (kind, zone, sensitive): (String, String, bool) = db
            .query_row(
                "SELECT kind, zone, isSensitive FROM item WHERE rowID = ? AND id = ?",
                rusqlite::params![row, id.as_bytes()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .ok()?;
        let image = if sensitive || matches!(kind.as_str(), "text" | "richText" | "link" | "color")
        {
            None
        } else {
            let item = loading::reader(database).ok()?.item_summary(row, id).ok()?;
            card_media::load_media(database, &item, MediaTarget::List).thumbnail
        };
        Some(Self {
            kind,
            area: Some(zone),
            image,
        })
    }
}

impl RenderOnce for ItemLabel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            row_id,
            id,
            deleted,
            title,
            database,
            dark,
            chinese,
        } = self;
        let sensitive = title == localized("Sensitive content", chinese, false);
        let key = if sensitive { "masked" } else { "item-detail" };
        let state = window.use_keyed_state(key, cx, |_, cx: &mut Context<ItemDetail>| {
            cx.on_release(|detail, cx| {
                if let Some(image) = detail.image.take() {
                    cx.drop_image(image, None);
                }
            })
            .detach();
            cx.spawn(async move |weak, cx| {
                let result = cx
                    .background_spawn(async move { ItemDetail::read(&database, row_id, id) })
                    .await;
                if let Some(result) = result {
                    let _ = weak.update(cx, |detail, cx| {
                        *detail = result;
                        cx.notify();
                    });
                }
            })
            .detach();
            ItemDetail::default()
        });
        let detail = state.read(cx);
        let area = if deleted {
            Some("recentlyDeleted")
        } else {
            detail.area.as_deref()
        };
        let kind = if detail.kind.is_empty() {
            "file"
        } else {
            detail.kind.as_str()
        };
        let label = if title.is_empty() {
            localized(&format!("kind.single.{kind}"), chinese, false).to_owned()
        } else {
            title
        };
        let icon = match detail.image.as_ref().filter(|_| !sensitive) {
            Some(image) => img(image.clone())
                .size(px(26.))
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => symbol(icon_name(kind), if dark { 0xa6a6aa } else { 0x76767a }, 18.)
                .into_any_element(),
        };
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .size(px(26.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().truncate().child(label))
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .h(px(16.))
                            .text_color(secondary_text_color(dark))
                            .when_some(area, |label, area| {
                                label.child(
                                    localized(&format!("area.{area}"), chinese, false).to_owned(),
                                )
                            }),
                    ),
            )
    }
}
