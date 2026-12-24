use super::*;
use crate::Runtime;
use gpui::{
    AnyElement, ClickEvent, ClipboardItem, HighlightStyle, KeyDownEvent, MouseMoveEvent,
    MouseUpEvent, Rgba, ScrollDelta, ScrollWheelEvent, StyledText, TextLayout,
};
use std::ops::Range;
use wdrop_persistence::{PersistenceError, Representation};
use wdrop_platform::PasteRequest;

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
    use gpui::{Modifiers, TestAppContext};
    use std::time::Duration;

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
        let mut preview_cx = gpui::VisualTestContext::from_window(preview.into(), &cx);
        preview_cx.run_until_parked();
        let bounds = preview_cx
            .debug_bounds("preview-text")
            .expect("OCR text is rendered");
        let start = bounds.origin + point(px(2.), px(10.));
        let end = start + point(px(23.), px(0.));
        preview_cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
        preview_cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
        preview_cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        preview_cx.simulate_keystrokes("cmd-c");
        let partial = preview_cx
            .read_from_clipboard()
            .and_then(|c| c.text())
            .unwrap();
        assert!(
            !partial.is_empty()
                && partial != "Orbit receipt"
                && "Orbit receipt".starts_with(&partial),
            "selected {partial:?}"
        );
        preview_cx.simulate_keystrokes("cmd-a cmd-c");
        assert_eq!(
            preview_cx
                .read_from_clipboard()
                .and_then(|c| c.text())
                .as_deref(),
            Some("Orbit receipt")
        );
        preview_cx.simulate_keystrokes("ctrl-a ctrl-c");
        assert_eq!(
            preview_cx
                .read_from_clipboard()
                .and_then(|c| c.text())
                .as_deref(),
            Some("Orbit receipt")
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
    fn sheet_opens_png_preview_and_escape_closes_it(cx: &mut TestAppContext) {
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

        #[cfg(windows)]
        {
            let position = cx.debug_bounds("card-0").unwrap().center();
            cx.simulate_mouse_down(position, gpui::MouseButton::Right, Modifiers::none());
            cx.simulate_mouse_up(position, gpui::MouseButton::Right, Modifiers::none());
            cx.run_until_parked();
            cx.simulate_keystrokes("down down down enter");
        }
        #[cfg(not(windows))]
        cx.simulate_keystrokes("space");
        cx.run_until_parked();
        let preview = cx
            .windows()
            .into_iter()
            .find_map(|window| window.downcast::<Preview>())
            .expect("Preview opens");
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

const PREVIEW_IMAGE_HEIGHT: f32 = 320.0;
const MIN_ZOOM: f32 = 1.0;
const MAX_ZOOM: f32 = 8.0;

fn char_boundary_floor(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn char_boundary_ceil(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

fn clamped_selection(text: &str, selection: &Range<usize>) -> Range<usize> {
    let start = char_boundary_floor(text, selection.start);
    let end = char_boundary_ceil(text, selection.end);
    start..end.max(start)
}

fn preview_highlights(
    text: &str,
    base: Vec<(Range<usize>, HighlightStyle)>,
    selection: &Range<usize>,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let selection = clamped_selection(text, selection);
    if selection.is_empty() {
        return base;
    }
    let mut boundaries = vec![0, text.len(), selection.start, selection.end];
    for (range, _) in &base {
        boundaries.push(char_boundary_floor(text, range.start));
        boundaries.push(char_boundary_ceil(text, range.end));
    }
    boundaries.sort_unstable();
    boundaries.dedup();
    let mut out = Vec::new();
    for pair in boundaries.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if start >= end {
            continue;
        }
        let base_style = base
            .iter()
            .find(|(range, _)| range.start <= start && end <= range.end)
            .map(|(_, style)| style.clone());
        let selected = selection.start <= start && end <= selection.end;
        if base_style.is_none() && !selected {
            continue;
        }
        let mut style = base_style.unwrap_or_default();
        if selected {
            style.background_color = Some(rgba(0x0a84ff60).into());
        }
        out.push((start..end, style));
    }
    out
}

struct Preview {
    focus: FocusHandle,
    data: PreviewData,
    chinese: bool,
    zoom: f32,
    offset: gpui::Point<gpui::Pixels>,
    drag: Option<(gpui::Point<gpui::Pixels>, gpui::Point<gpui::Pixels>)>,
    text_anchor: Option<usize>,
    text_selection: Range<usize>,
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
                            view.zoom = 1.0;
                            view.offset = point(px(0.), px(0.));
                            view.drag = None;
                            view.text_anchor = None;
                            view.text_selection = 0..0;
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
            zoom: 1.0,
            offset: point(px(0.), px(0.)),
            drag: None,
            text_anchor: None,
            text_selection: 0..0,
            _observation: observation,
        }
    }

    fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        self.zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        if self.zoom <= MIN_ZOOM {
            self.offset = point(px(0.), px(0.));
            self.drag = None;
        }
        cx.notify();
    }

    fn selectable_text(
        &self,
        text: &str,
        base_highlights: Vec<(Range<usize>, HighlightStyle)>,
        font_size: f32,
        line_height: f32,
        monospace: bool,
        cx: &mut Context<Self>,
    ) -> (AnyElement, TextLayout) {
        let selection = clamped_selection(text, &self.text_selection);
        let highlights = preview_highlights(text, base_highlights, &selection);
        let styled = StyledText::new(text.to_owned()).with_highlights(highlights);
        let layout = styled.layout().clone();
        let down_layout = layout.clone();
        let text_len = text.len();
        let element = div()
            .id("preview-text")
            .debug_selector(|| "preview-text".into())
            .w_full()
            .cursor_text()
            .text_size(px(font_size))
            .line_height(px(line_height))
            .when(monospace, |el| el.font_family("Consolas"))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus);
                    let start = down_layout
                        .index_for_position(event.position)
                        .unwrap_or_else(|index| index)
                        .min(text_len);
                    this.text_anchor = Some(start);
                    this.text_selection = start..start;
                    cx.notify();
                }),
            )
            .on_mouse_down_out(cx.listener(|this, _event: &MouseDownEvent, _window, cx| {
                this.text_anchor = None;
                if !this.text_selection.is_empty() {
                    this.text_selection = 0..0;
                    cx.notify();
                }
            }))
            .child(div().child(styled));
        (element.into_any_element(), layout)
    }

    fn copy_preview_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(runtime) = cx.try_global::<Runtime>() {
            let Ok(board) = runtime.0.read_with(cx, |sheet, _| sheet.pasteboard.clone()) else {
                return;
            };
            if PasteRequest::prepare(board)
                .write(&[Representation::plain_text(text)])
                .is_err()
            {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
            }
        } else {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
        }
    }

    fn image_section(
        &self,
        image: card_media::PreviewImage,
        width: gpui::Pixels,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (natural_width, natural_height) = self.data.media.pixels.unwrap_or((4, 3));
        let natural_width = natural_width.max(1) as f32;
        let natural_height = natural_height.max(1) as f32;
        let container_width = f32::from(width).max(120.0);
        let fit = (container_width / natural_width).min(PREVIEW_IMAGE_HEIGHT / natural_height);
        let zoom = self.zoom;
        let shown_width = natural_width * fit * zoom;
        let shown_height = natural_height * fit * zoom;
        let left = (container_width - shown_width) / 2.0 + f32::from(self.offset.x);
        let top = (PREVIEW_IMAGE_HEIGHT - shown_height) / 2.0 + f32::from(self.offset.y);
        div()
            .id("preview-image")
            .relative()
            .w_full()
            .h(px(PREVIEW_IMAGE_HEIGHT))
            .mb(px(12.))
            .overflow_hidden()
            .rounded(px(8.))
            .bg(card_header_color(dark))
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _window, cx| {
                if !event.modifiers.control && !event.modifiers.platform {
                    return;
                }
                let delta = match event.delta {
                    ScrollDelta::Lines(delta) => delta.y,
                    ScrollDelta::Pixels(delta) => f32::from(delta.y) / 40.0,
                };
                if delta == 0.0 {
                    return;
                }
                let factor = if delta > 0.0 { 1.1 } else { 1.0 / 1.1 };
                this.set_zoom(this.zoom * factor, cx);
                cx.stop_propagation();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                    if this.zoom > MIN_ZOOM {
                        this.drag = Some((event.position, this.offset));
                        cx.stop_propagation();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                if let Some((start, offset)) = this.drag {
                    let x = f32::from(offset.x) + f32::from(event.position.x) - f32::from(start.x);
                    let y = f32::from(offset.y) + f32::from(event.position.y) - f32::from(start.y);
                    this.offset = point(px(x), px(y));
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _event: &MouseUpEvent, _window, _cx| {
                    this.drag = None;
                }),
            )
            .child(
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(shown_width))
                    .h(px(shown_height))
                    .child(image),
            )
    }
}

impl Render for Preview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let item = &self.data.item;
        let title = item.title.clone();
        let kind = item.kind.clone();
        let kind = kind.as_str();
        let rich = self.data.media.rich.clone();
        let image_width = window.viewport_size().width - px(40.);
        let image_section = self.data.media.preview_image(false, true).map(|image| {
            self.image_section(image, image_width, dark, cx)
                .into_any_element()
        });
        let code = if rich.is_none() && matches!(kind, "text" | "link" | "color") {
            code_syntax::highlight(&self.data.text, item.category.as_deref(), dark)
        } else {
            None
        };
        let mut selection_target: Option<(TextLayout, String)> = None;
        let body: Option<AnyElement> = if let Some(rich) = rich {
            let (element, layout) =
                self.selectable_text(&rich.text, rich.styles, 14.0, 21.0, false, cx);
            selection_target = Some((layout, rich.text));
            Some(element)
        } else if kind == "color" {
            let hex = self.data.text.trim().to_owned();
            let color = Rgba::try_from(hex.as_str()).unwrap_or(rgb(0));
            let light = 0.299 * color.r + 0.587 * color.g + 0.114 * color.b > 0.6;
            Some(
                div()
                    .mb(px(16.))
                    .w_full()
                    .h(px(180.))
                    .rounded(px(10.))
                    .bg(color)
                    .flex()
                    .items_end()
                    .p(px(14.))
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .font_family("Menlo")
                    .text_color(if light { rgb(0x202124) } else { rgb(0xffffff) })
                    .child(hex)
                    .into_any_element(),
            )
        } else if kind == "link" {
            let address = self.data.text.trim().to_owned();
            let without_scheme = address
                .split_once("://")
                .map_or(address.clone(), |(_, rest)| rest.to_owned());
            let host = address
                .split_once("://")
                .map_or(address.as_str(), |(_, rest)| rest)
                .split('/')
                .next()
                .unwrap_or("")
                .to_owned();
            let (element, layout) =
                self.selectable_text(&without_scheme, Vec::new(), 14.0, 21.0, false, cx);
            selection_target = Some((layout, without_scheme));
            Some(
                div()
                    .child(
                        div()
                            .mb(px(12.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(secondary_text_color(dark))
                            .child(tinted_symbol("link", secondary_text_color(dark), 11.))
                            .child(host),
                    )
                    .child(element)
                    .into_any_element(),
            )
        } else {
            match code {
                Some(highlights) => {
                    let (element, layout) =
                        self.selectable_text(&self.data.text, highlights, 13.0, 20.0, true, cx);
                    selection_target = Some((layout, self.data.text.clone()));
                    Some(element)
                }
                None => {
                    let (element, layout) =
                        self.selectable_text(&self.data.text, Vec::new(), 14.0, 21.0, false, cx);
                    selection_target = Some((layout, self.data.text.clone()));
                    Some(element)
                }
            }
        };
        let drag_layout = selection_target.as_ref().map(|(layout, _)| layout.clone());
        let drag_text_len = selection_target.as_ref().map_or(0, |(_, text)| text.len());
        let root = div()
            .id(self.data.item.id.unwrap())
            .size_full()
            .overflow_y_scroll()
            .track_focus(&self.focus)
            .p(px(20.))
            .bg(card_fill_color(dark))
            .text_color(primary_text_color(dark))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                if matches!(key, "escape" | "space")
                    || event.keystroke.modifiers.platform && key == "w"
                {
                    window.remove_window();
                    cx.stop_propagation();
                    return;
                }
                let primary =
                    event.keystroke.modifiers.platform || event.keystroke.modifiers.control;
                if !primary || event.keystroke.modifiers.alt || event.keystroke.modifiers.shift {
                    return;
                }
                match key {
                    "a" => {
                        if let Some((_, text)) = &selection_target {
                            this.text_anchor = None;
                            this.text_selection = 0..text.len();
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }
                    "c" => {
                        if let Some((_, text)) = &selection_target {
                            let selection = clamped_selection(text, &this.text_selection);
                            if !selection.is_empty()
                                && let Some(selected) = text.get(selection)
                            {
                                this.copy_preview_text(selected, cx);
                            }
                        }
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }))
            .on_mouse_move(
                cx.listener(move |this, event: &MouseMoveEvent, _window, cx| {
                    if event.dragging()
                        && let Some(anchor) = this.text_anchor
                        && let Some(layout) = &drag_layout
                    {
                        let end = layout
                            .index_for_position(event.position)
                            .unwrap_or_else(|index| index)
                            .min(drag_text_len);
                        this.text_selection = anchor.min(end)..anchor.max(end);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _event: &MouseUpEvent, _window, cx| {
                    if this.text_anchor.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .when(
                !title.is_empty() && !self.data.text.starts_with(title.as_str()),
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
            .when_some(image_section, |el, section| el.child(section))
            .when(
                self.data.media.thumbnail.is_some() && self.data.media.pixels.is_some(),
                |el| {
                    el.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .mb(px(14.))
                            .text_size(px(12.))
                            .text_color(secondary_text_color(dark))
                            .child(
                                div()
                                    .id("preview-zoom-out")
                                    .px(px(8.))
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .bg(card_header_color(dark))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                        this.set_zoom(this.zoom / 1.25, cx);
                                    }))
                                    .child("−"),
                            )
                            .child(
                                div()
                                    .min_w(px(48.))
                                    .child(format!("{}%", (self.zoom * 100.0).round() as i32)),
                            )
                            .child(
                                div()
                                    .id("preview-zoom-in")
                                    .px(px(8.))
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .bg(card_header_color(dark))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                        this.set_zoom(this.zoom * 1.25, cx);
                                    }))
                                    .child("+"),
                            )
                            .child(
                                div()
                                    .id("preview-zoom-reset")
                                    .px(px(8.))
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .bg(card_header_color(dark))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                        this.set_zoom(1.0, cx);
                                    }))
                                    .child(localized("Actual Size", self.chinese, false)),
                            ),
                    )
                },
            )
            .when_some(body, |el, body| el.child(body))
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
            });
        root
    }
}
