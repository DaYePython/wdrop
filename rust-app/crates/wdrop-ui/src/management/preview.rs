use super::*;
use gpui::{ObjectFit, RenderImage, img};
use std::sync::Arc;
use wdrop_persistence::PersistenceError;

impl ManagementWindow {
    pub(super) fn outbox(&self) -> PathBuf {
        if self.writable {
            self.database.with_file_name("outbox")
        } else {
            std::env::temp_dir().join("wdrop-rust-dev").join("outbox")
        }
    }
    pub(super) fn open_item(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(item) = self.rows.iter().find(|row| row.row_id == id) else {
            return;
        };
        if self.section == Section::RecentlyDeleted || (!item.is_file && item.kind != "link") {
            self.preview_item(id, cx);
        } else {
            self.open_files(item.clone(), false, cx);
        }
    }
    pub(super) fn open_files(&mut self, item: ItemSummary, reveal: bool, cx: &mut Context<Self>) {
        if self.section == Section::RecentlyDeleted {
            return;
        }
        let db = self.database.clone();
        let outbox = self.outbox();
        let read = cx.background_spawn(async move {
            let formats = loading::reader(&db)?
                .clipboard_export(std::slice::from_ref(&item), !item.is_file, &outbox)?
                .formats;
            let mut urls = Vec::new();
            for format in formats {
                let Ok(raw) = std::str::from_utf8(&format.data) else {
                    continue;
                };
                let Ok(url) = url::Url::parse(raw.trim()) else {
                    continue;
                };
                if (item.is_file && format.type_id == "public.file-url" && url.scheme() == "file")
                    || (item.kind == "link" && matches!(url.scheme(), "http" | "https"))
                {
                    urls.push(url.to_string());
                }
            }
            Ok::<_, PersistenceError>(urls)
        });
        self.export_task = Some(cx.spawn(async move |weak, cx| {
            let result = read.await;
            let _ = weak.update(cx, |m, cx| {
                if !result.is_ok_and(|urls| Mac::show_urls(&urls, reveal)) {
                    m.show_notice(m.t("Unavailable"), cx);
                }
            });
        }));
    }
    pub(super) fn edit_item(
        &mut self,
        item: ItemSummary,
        ids: Vec<(i64, uuid::Uuid)>,
        cx: &mut Context<Self>,
    ) {
        let db = self.database.clone();
        let outbox = self.outbox();
        let title = self.t("Edit");
        let chinese = self.chinese;
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_spawn(async move {
                    let exported =
                        loading::reader(&db)?.clipboard_export(&[item], true, &outbox)?;
                    let format = exported
                        .formats
                        .first()
                        .ok_or(PersistenceError::ItemUnavailable)?;
                    String::from_utf8(format.data.clone())
                        .map_err(|_| PersistenceError::ItemUnavailable)
                })
                .await;
            let Ok(initial) = result else {
                let _ = weak.update(cx, |m, cx| m.show_notice(m.t("Unavailable"), cx));
                return;
            };
            if let Some(value) = Mac::edit_text(title, initial.clone(), chinese).await
                && value != initial
            {
                let _ = weak.update(cx, |m, cx| {
                    m.manage(ids, ManagementAction::EditText(value), cx)
                });
            }
        })
        .detach();
    }
    pub(super) fn preview_item(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(item) = self.rows.iter().find(|row| row.row_id == id).cloned() else {
            return;
        };
        let Some(uuid) = item.id else {
            self.show_notice(self.t("Unavailable"), cx);
            return;
        };
        self.preview_identity(id, uuid, cx);
    }

    pub(crate) fn preview_storage_item(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(Some((row, id, _))) = self
            .storage_usage
            .as_ref()
            .and_then(|usage| usage.largest_ids.get(index))
        {
            self.preview_identity(*row, *id, cx);
        } else {
            self.show_notice(self.t("Unavailable"), cx);
        }
    }

    pub(crate) fn storage_item_menu(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(Some((row, id, deleted))) = self
            .storage_usage
            .as_ref()
            .and_then(|usage| usage.largest_ids.get(index))
            .copied()
        else {
            return;
        };
        let mut entries = vec![MenuEntry::Item(self.t("View Item"), 0_u8, false)];
        if self.writable {
            if deleted {
                entries.push(MenuEntry::Item(self.t("Restore"), 2, false));
                entries.push(MenuEntry::Item(self.t("Delete Permanently"), 1, false));
            } else {
                entries.push(MenuEntry::Item(self.t("Delete"), 1, false));
            }
        }
        self.menu(entries, cx, move |m, delete, cx| match delete {
            0 => m.preview_identity(row, id, cx),
            1 if deleted => {
                m.confirmation = Some(Confirmation {
                    title: m.t("Delete permanently?"),
                    message: m.t("You can't undo this."),
                    confirm_title: m.t("Delete Permanently"),
                    action: ConfirmationAction::DeleteItems(vec![(row, id)]),
                });
                cx.notify();
            }
            1 => m.manage(vec![(row, id)], ManagementAction::Delete, cx),
            2 => m.restore_storage_item(row, id, cx),
            _ => {}
        });
    }

    fn preview_identity(&mut self, id: i64, uuid: uuid::Uuid, cx: &mut Context<Self>) {
        self.preview_generation = self.preview_generation.wrapping_add(1);
        let generation = self.preview_generation;
        let database = self.database.clone();
        let chinese = self.chinese;
        let read = cx.background_spawn(async move {
            let db = loading::reader(&database)?;
            // Observe the same connection from before the first read so an edit
            // while the preview is opening cannot be lost.
            let version = db.data_version()?;
            let data = PreviewData::load(&database, &db, id, uuid)?;
            Ok::<_, PersistenceError>((database, db, version, data))
        });
        self.export_task = Some(cx.spawn(async move |weak, cx| {
            let result = read.await;
            let _ = weak.update(cx, |m, cx| {
                if generation != m.preview_generation {
                    return;
                }
                let Ok((database, db, version, data)) = result else {
                    m.show_notice(m.t("Unavailable"), cx);
                    return;
                };
                if let Some(handle) = cx
                    .windows()
                    .into_iter()
                    .find_map(|w| w.downcast::<Preview>())
                {
                    let result = handle.update(cx, move |_, window, cx| {
                        window.replace_root(cx, move |window, cx| {
                            Preview::new(database, db, version, data, chinese, window, cx)
                        });
                        window.activate_window();
                    });
                    if let Err(error) = result {
                        m.show_notice(error.to_string(), cx);
                    }
                    return;
                }
                let options = WindowOptions {
                    window_bounds: Some(WindowBounds::centered(size(px(680.), px(470.)), cx)),
                    window_min_size: Some(size(px(560.), px(320.))),
                    ..Default::default()
                };
                if let Err(error) = cx.open_window(options, move |window, cx| {
                    cx.new(|cx| Preview::new(database, db, version, data, chinese, window, cx))
                }) {
                    m.show_notice(error.to_string(), cx);
                }
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use std::time::Duration;

    #[gpui::test]
    fn preview_reuses_window_and_tracks_only_the_open_item(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wdrop.sqlite");
        let db = DatabaseWriter::open(&path).unwrap();
        let first = db.add_text("First note", None).unwrap();
        let second = db.add_text("Second note", None).unwrap();
        let (manager, cx) = cx.add_window_view(|window, cx| {
            ManagementWindow::new(path, true, false, Destination::Manage, window, cx)
        });
        cx.run_until_parked();
        let id = manager.update(cx, |m, cx| {
            m.preview_item(first, cx);
            m.rows
                .iter()
                .find(|item| item.row_id == second)
                .unwrap()
                .id
                .unwrap()
        });
        cx.run_until_parked();
        let preview = cx
            .windows()
            .into_iter()
            .find_map(|w| w.downcast::<Preview>())
            .unwrap();
        assert_eq!(
            preview.read_with(cx, |p, _| p.data.text.clone()).unwrap(),
            "First note"
        );
        manager.update(cx, |m, cx| {
            m.preview_item(first, cx);
            m.preview_item(second, cx);
        });
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2, "one manager and one preview");
        assert_eq!(
            preview.read_with(cx, |p, _| p.data.text.clone()).unwrap(),
            "Second note"
        );
        db.manage(
            &[(second, id)],
            ManagementAction::EditText("Revised text".into()),
        )
        .unwrap();
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(
            preview.read_with(cx, |p, _| p.data.text.clone()).unwrap(),
            "Revised text"
        );
        db.manage(&[(second, id)], ManagementAction::Delete)
            .unwrap();
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(
            cx.windows().len(),
            2,
            "items in Recently Deleted can still be viewed"
        );
        db.manage(&[(second, id)], ManagementAction::DeletePermanently)
            .unwrap();
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
    }
}

struct PreviewData {
    item: ItemSummary,
    text: String,
    image: Option<Arc<RenderImage>>,
}

impl PreviewData {
    fn load(
        path: &Path,
        db: &wdrop_persistence::DatabaseReader,
        row: i64,
        id: uuid::Uuid,
    ) -> Result<Self, PersistenceError> {
        use unicode_segmentation::UnicodeSegmentation;
        let item = db.item_summary(row, id)?;
        let mut text = db.item_preview(&item)?;
        if let Some((end, _)) = text.grapheme_indices(true).nth(20_000) {
            text.truncate(end);
        }
        let image =
            card_media::load_media(path, &item, card_media::MediaTarget::Inspector).thumbnail;
        Ok(Self { item, text, image })
    }

    fn set_title(&self, window: &mut Window, chinese: bool) {
        window.set_window_title(if self.item.title.is_empty() {
            localized("View Item", chinese, false)
        } else {
            &self.item.title
        });
    }
}

struct Preview {
    focus: FocusHandle,
    data: PreviewData,
    chinese: bool,
    _observation: Task<()>,
}

impl Preview {
    fn new(
        path: PathBuf,
        mut db: wdrop_persistence::DatabaseReader,
        mut version: i64,
        data: PreviewData,
        chinese: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus);
        data.set_title(window, chinese);
        let row = data.item.row_id;
        let id = data.item.id.expect("item_summary matched a UUID");
        cx.on_release(|view, cx| {
            if let Some(image) = view.data.image.take() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        let observation = cx.spawn_in(window, async move |weak, cx| {
            while let Some((reader, current)) = loading::next_change(db, version, cx).await {
                version = current;
                let path = path.clone();
                let (reader, update) = cx
                    .background_spawn(async move {
                        let update = PreviewData::load(&path, &reader, row, id);
                        (reader, update)
                    })
                    .await;
                db = reader;
                if weak
                    .update_in(cx, |view, window, cx| match update {
                        Ok(data) => {
                            if let Some(old) = view.data.image.take() {
                                cx.drop_image(old, Some(window));
                            }
                            data.set_title(window, chinese);
                            view.data = data;
                            cx.notify();
                        }
                        Err(PersistenceError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => {
                            window.remove_window()
                        }
                        Err(_) => {} // Keep the last readable content for transient I/O errors.
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            focus,
            data,
            chinese,
            _observation: observation,
        }
    }
}
impl Render for Preview {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let title = &self.data.item.title;
        div()
            .id(self.data.item.id.unwrap())
            .size_full()
            .overflow_y_scroll()
            .track_focus(&self.focus)
            .p(px(20.))
            .bg(card_fill_color(dark))
            .text_color(primary_text_color(dark))
            .on_key_down(|event, window, cx| {
                if matches!(event.keystroke.key.as_str(), "escape" | "space")
                    || event.keystroke.modifiers.platform && event.keystroke.key == "w"
                {
                    window.remove_window();
                    cx.stop_propagation();
                }
            })
            .when(
                !title.is_empty() && !self.data.text.starts_with(title),
                |el| {
                    el.child(
                        div()
                            .mb(px(16.))
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title.clone()),
                    )
                },
            )
            .when_some(self.data.image.clone(), |el, image| {
                el.child(
                    img(image)
                        .w_full()
                        .h(px(320.))
                        .object_fit(ObjectFit::Contain),
                )
            })
            .child(
                div()
                    .text_size(px(14.))
                    .line_height(px(21.))
                    .child(self.data.text.clone()),
            )
            .when(self.data.item.text_character_count > 20_000, |el| {
                el.child(
                    div()
                        .mt(px(16.))
                        .text_color(secondary_text_color(dark))
                        .child(
                            localized("Showing first %@ of %@ characters", self.chinese, false)
                                .replacen("%@", "20,000", 1)
                                .replace("%@", &self.data.item.text_character_count.to_string()),
                        ),
                )
            })
    }
}
