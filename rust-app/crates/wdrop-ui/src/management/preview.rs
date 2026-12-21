use super::*;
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
                if !result.is_ok_and(|urls| Platform::show_urls(&urls, reveal)) {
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
        if !CAPABILITIES.native_dialogs.available() {
            self.show_notice(self.t("Unavailable"), cx);
            return;
        }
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
            if let Some(value) = Platform::edit_text(title, initial.clone(), chinese).await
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
        let uuid = item.id;
        let expected = uuid.is_none().then_some(item);
        self.preview_identity(id, uuid, expected, cx);
    }

    pub(crate) fn preview_storage_item(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(Some((row, id, _))) = self
            .storage_usage
            .as_ref()
            .and_then(|usage| usage.largest_ids.get(index))
        {
            self.preview_identity(*row, Some(*id), None, cx);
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
            0 => m.preview_identity(row, Some(id), None, cx),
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

    fn preview_identity(
        &mut self,
        id: i64,
        uuid: Option<uuid::Uuid>,
        expected: Option<ItemSummary>,
        cx: &mut Context<Self>,
    ) {
        self.preview_generation = self.preview_generation.wrapping_add(1);
        let generation = self.preview_generation;
        let database = self.database.clone();
        let chinese = self.chinese;
        let read = cx.background_spawn(async move {
            let db = loading::reader(&database)?;
            // Observe the same connection from before the first read so an edit
            // while the preview is opening cannot be lost.
            let version = db.data_version()?;
            let data = PreviewData::load(&database, &db, id, uuid, expected)?;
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
                if let Err(error) = present_preview_window(database, db, version, data, chinese, cx)
                {
                    m.show_notice(error, cx);
                }
            });
        }));
    }
}

pub(crate) fn present_preview_window(
    database: PathBuf,
    db: wdrop_persistence::DatabaseReader,
    version: i64,
    data: PreviewData,
    chinese: bool,
    cx: &mut App,
) -> Result<(), String> {
    if let Some(handle) = cx
        .windows()
        .into_iter()
        .find_map(|window| window.downcast::<Preview>())
    {
        handle
            .update(cx, move |_, window, cx| {
                window.replace_root(cx, move |window, cx| {
                    Preview::new(database, db, version, data, chinese, window, cx)
                });
                window.activate_window();
            })
            .map_err(|error| error.to_string())?;
        return Ok(());
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(size(px(680.), px(470.)), cx)),
        window_min_size: Some(size(px(560.), px(320.))),
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        cx.new(|cx| Preview::new(database, db, version, data, chinese, window, cx))
    })
    .map(|_| ())
    .map_err(|error| error.to_string())
}

pub(crate) fn preview_window_open(cx: &mut App) -> bool {
    cx.windows()
        .into_iter()
        .any(|window| window.downcast::<Preview>().is_some())
}

pub(crate) fn preview_window_active(cx: &mut App) -> bool {
    cx.windows()
        .into_iter()
        .find_map(|window| window.downcast::<Preview>())
        .and_then(|handle| {
            handle
                .update(cx, |_, window, _| window.is_window_active())
                .ok()
        })
        .unwrap_or(false)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn close_preview_window(cx: &mut App) {
    for handle in cx
        .windows()
        .into_iter()
        .filter_map(|window| window.downcast::<Preview>())
    {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use std::time::Duration;
    #[cfg(not(target_os = "macos"))]
    use wdrop_persistence::Representation;

    #[gpui::test]
    #[ignore = "Scripts/test-rust-extraction.sh prepares a temporary Swift library"]
    fn swift_extraction_in_library_previews(cx: &mut TestAppContext) {
        let root = std::env::var_os("WDROP_EXTRACTION_FIXTURE").unwrap();
        let path = PathBuf::from(root).join("Library/wdrop.sqlite");
        let reader = loading::reader(&path).unwrap();
        assert!(
            reader
                .search_items("library", "ExcludedPage", 1)
                .unwrap()
                .is_empty()
        );
        let (manager, cx) = cx.add_window_view(|window, cx| {
            let mut m = ManagementWindow::new(path, false, false, Destination::Manage, window, cx);
            m.shows_inspector = true;
            m.layout = Layout::List;
            m
        });
        cx.simulate_resize(gpui::size(px(1120.), px(720.)));
        cx.run_until_parked();
        for (needle, title) in [
            ("Solstice", "report.pdf"),
            ("星河纪要", "notes.txt"),
            ("Quarterly", "image.png"),
        ] {
            manager.update(cx, |m, cx| {
                m.query = needle.into();
                m.refresh(cx);
            });
            cx.run_until_parked();
            let row = manager.read_with(cx, |m, _| {
                assert_eq!(m.rows.len(), 1, "{needle}");
                assert_eq!(m.rows[0].title, title);
                m.rows[0].row_id
            });
            for selector in ["row-0", "inspector-text"] {
                let bounds = cx.debug_bounds(selector).expect(selector);
                cx.simulate_click(bounds.center(), gpui::Modifiers::none());
                cx.run_until_parked();
            }
            cx.simulate_keystrokes("cmd-a cmd-c");
            let excerpt = cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
            assert!(excerpt.contains(needle), "inspector for {title}");
            assert!(!excerpt.contains(title));
            manager.update(cx, |m, cx| m.preview_item(row, cx));
            cx.run_until_parked();
            let preview = cx
                .windows()
                .into_iter()
                .find_map(|w| w.downcast::<Preview>())
                .unwrap();
            let text = preview.read_with(cx, |p, _| p.data.text.clone()).unwrap();
            assert!(text.contains(&excerpt), "View Item for {title}");
        }
    }

    #[gpui::test]
    fn library_ocr_hit_is_readable_in_view_item(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wdrop.sqlite");
        let db = DatabaseWriter::open(&path).unwrap();
        let row = db.add_text("Screenshot", None).unwrap();
        rusqlite::Connection::open(&path).unwrap().execute(
            "UPDATE item SET kind='image',searchText='',recognizedText='Orbit receipt',recognizedAt=createdAt WHERE rowID=?", [row]
        ).unwrap();
        let reader = loading::reader(&path).unwrap();
        let hits = reader.search_items("library", "orbit", 10).unwrap();
        assert_eq!(hits[0].row_id, row);
        let (manager, cx) = cx.add_window_view(|window, cx| {
            ManagementWindow::new(path, false, false, Destination::Manage, window, cx)
        });
        cx.run_until_parked();
        manager.update(cx, |m, cx| m.preview_item(row, cx));
        cx.run_until_parked();
        let preview = cx
            .windows()
            .into_iter()
            .find_map(|w| w.downcast::<Preview>())
            .unwrap();
        assert_eq!(
            preview.read_with(cx, |p, _| p.data.text.clone()).unwrap(),
            "Orbit receipt"
        );
    }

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

    #[cfg(not(target_os = "macos"))]
    #[gpui::test]
    fn sheet_space_opens_png_preview_and_escape_closes_it(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&database).unwrap();
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut output = encoder.write_header().unwrap();
            output
                .write_image_data(&[255, 0, 0, 255, 0, 255, 0, 255])
                .unwrap();
        }
        writer
            .save_clipboard(
                &[Representation {
                    item_index: 0,
                    type_id: "public.png".into(),
                    data: bytes,
                }],
                None,
                None,
            )
            .unwrap();
        drop(writer);

        cx.update(TextInput::bind_keys);
        let (sheet, cx) = cx.add_window_view(|window, cx| {
            SheetWindow::new(
                database,
                wdrop_domain::Zone::Clipboard,
                wdrop_domain::SheetCardSize::Medium,
                false,
                window,
                cx,
            )
        });
        cx.simulate_resize(size(px(1440.), px(316.)));
        cx.run_until_parked();
        sheet.read_with(cx, |sheet, _| {
            assert_eq!(sheet.items().len(), 1);
            assert_eq!(sheet.selection.current(), Some(0));
        });

        cx.simulate_keystrokes("space");
        cx.run_until_parked();
        let preview = cx
            .windows()
            .into_iter()
            .find_map(|window| window.downcast::<Preview>())
            .expect("Space opens the preview window");
        assert!(
            preview
                .read_with(cx, |preview, _| preview.data.media.thumbnail.is_some())
                .unwrap()
        );

        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(
            cx.windows()
                .into_iter()
                .all(|window| window.downcast::<Preview>().is_none())
        );
    }
}

pub(crate) struct PreviewData {
    item: ItemSummary,
    text: String,
    media: card_media::CardMedia,
}

impl PreviewData {
    pub(crate) fn load(
        path: &Path,
        db: &wdrop_persistence::DatabaseReader,
        row: i64,
        id: Option<uuid::Uuid>,
        expected: Option<ItemSummary>,
    ) -> Result<Self, PersistenceError> {
        use unicode_segmentation::UnicodeSegmentation;
        let item = match id {
            Some(id) => db.item_summary(row, id)?,
            None => {
                let expected = expected.ok_or(PersistenceError::ItemUnavailable)?;
                let item = db.item_summary_by_row(row)?;
                if item != expected
                    || item.zone != expected.zone
                    || item.is_preview_only != expected.is_preview_only
                {
                    return Err(PersistenceError::ItemUnavailable);
                }
                item
            }
        };
        let mut text = db.item_preview(&item)?;
        if item.kind == "image"
            && let Some(ocr) = db.extracted_preview(&item)?
        {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&ocr);
        }
        if let Some((end, _)) = text.grapheme_indices(true).nth(20_000) {
            text.truncate(end);
        }
        let media = card_media::load_media(path, &item, card_media::MediaTarget::Preview);
        Ok(Self { item, text, media })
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
        let id = data.item.id;
        let expected = id.is_none().then(|| data.item.clone());
        cx.on_release(|view, cx| {
            if let Some(image) = view.data.media.thumbnail.take() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        let observation = cx.spawn_in(window, async move |weak, cx| {
            while let Some((reader, current)) = loading::next_change(db, version, cx).await {
                version = current;
                let path = path.clone();
                let expected = expected.clone();
                let (reader, update) = cx
                    .background_spawn(async move {
                        let update = PreviewData::load(&path, &reader, row, id, expected);
                        (reader, update)
                    })
                    .await;
                db = reader;
                if weak
                    .update_in(cx, |view, window, cx| match update {
                        Ok(data) => {
                            if let Some(old) = view.data.media.thumbnail.take() {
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
            .when_some(self.data.media.preview_image(false, true), |el, image| {
                el.child(div().w_full().h(px(320.)).child(image))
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
