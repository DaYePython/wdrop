use super::*;
use crate::management::Destination;
use gpui::{Modifiers, ScrollDelta, ScrollWheelEvent, TestAppContext, VisualTestContext, size};
use wdrop_persistence::DatabaseWriter;

fn click(cx: &mut VisualTestContext, selector: &'static str, modifiers: Modifiers) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("Missing {selector}"));
    cx.simulate_click(bounds.center(), modifiers);
    cx.run_until_parked();
}

#[gpui::test]
fn grid_reflows_scrolls_and_shares_selection_with_the_table(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("wdrop.sqlite");
    let db = DatabaseWriter::open(&path).unwrap();
    let collection = db.create_collection("Design").unwrap();
    for index in 0..48 {
        db.add_text(&format!("Note {index:02}"), Some(collection))
            .unwrap();
    }
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut manager = ManagementWindow::new(path, false, true, Destination::Manage, window, cx);
        manager.shows_inspector = false;
        manager.layout = Layout::Grid;
        manager
    });
    cx.simulate_resize(size(px(1120.), px(720.)));
    cx.run_until_parked();
    view.update(cx, |m, cx| {
        m.browser.size = SheetCardSize::Medium;
        cx.notify();
    });
    cx.run_until_parked();
    let first = cx.debug_bounds("card-0").unwrap();
    assert_eq!(first.size, size(px(196.), px(224.)));
    assert_eq!(first.top(), px(60.));
    assert!((first.left() - px(355.)).abs() <= px(1.));
    assert_eq!(
        cx.debug_bounds("card-1").unwrap().left() - first.right(),
        px(18.)
    );
    assert_eq!(
        cx.debug_bounds("card-3").unwrap().top() - first.bottom(),
        px(18.)
    );
    assert!(cx.debug_bounds("card-47").is_none());
    view.read_with(cx, |m, _| {
        assert_eq!(
            m.header_colors.get(&m.rows[0].row_id).copied(),
            Some(rgb(0x2b6cd4))
        );
        assert!(m.browser.cache.get(m.rows[0].row_id).is_some());
        assert!(m.browser.cache.get(m.rows[47].row_id).is_none());
    });
    click(cx, "card-0", Modifiers::none());
    click(
        cx,
        "card-1",
        Modifiers {
            platform: true,
            ..Default::default()
        },
    );
    click(
        cx,
        "card-4",
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    view.read_with(cx, |m, _| assert_eq!(m.selected.len(), 5));
    view.update(cx, |m, cx| {
        m.limit = 24;
        m.refresh(cx);
    });
    cx.run_until_parked();
    cx.simulate_event(ScrollWheelEvent {
        position: first.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-6000.))),
        ..Default::default()
    });
    cx.run_until_parked();
    let previous_top = cx.debug_bounds("card-23").unwrap().top();
    click(cx, "browser-show-more", Modifiers::none());
    view.read_with(cx, |m, _| assert_eq!(m.rows.len(), 48));
    assert_eq!(cx.debug_bounds("card-23").unwrap().top(), previous_top);
    cx.simulate_event(ScrollWheelEvent {
        position: first.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-6000.))),
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("card-47").unwrap().bottom() <= px(696.));
    view.read_with(cx, |m, _| {
        assert!(m.browser.cache.get(m.rows[0].row_id).is_none());
        assert!(m.browser.cache.get(m.rows[47].row_id).is_some());
    });
    view.update(cx, |m, cx| {
        m.shows_inspector = true;
        m.layout = Layout::List;
        m.reset_browser(true, cx);
    });
    cx.run_until_parked();
    cx.executor().advance_clock(motion::BADGE.duration());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(
        cx.debug_bounds("browser-inspector").unwrap().size.width,
        px(268.)
    );
    let rows_top = cx.debug_bounds("row-0").unwrap().top();
    assert_eq!(
        rows_top,
        cx.debug_bounds("sort-Name").unwrap().bottom() + px(1.)
    );
    click(cx, "sort-Name", Modifiers::none());
    view.read_with(cx, |m, _| {
        assert_eq!(m.rows[0].title, "Note 00");
        assert_eq!(m.selected.len(), 5);
    });
    click(cx, "sort-Name", Modifiers::none());
    click(cx, "row-1", Modifiers::none());
    view.read_with(cx, |m, _| {
        assert_eq!(m.inspected_item().unwrap().title, "Note 46")
    });
    let text = cx.debug_bounds("inspector-text").unwrap();
    let start = text.origin + point(px(10.), px(17.));
    let end = start + point(px(23.), px(0.));
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    cx.simulate_keystrokes("cmd-c");
    let partial = cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
    assert!(!partial.is_empty() && partial != "Note 46" && "Note 46".starts_with(&partial));
    cx.simulate_keystrokes("cmd-a cmd-c");
    assert_eq!(
        cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("Note 46")
    );
    view.read_with(cx, |m, _| assert_eq!(m.selected.len(), 1));
    cx.simulate_resize(size(px(760.), px(480.)));
    cx.run_until_parked();
    cx.simulate_event(ScrollWheelEvent {
        position: point(px(360.), px(160.)),
        delta: ScrollDelta::Pixels(point(px(-700.), px(-280.))),
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("sort-Date Added").unwrap().right()
            <= cx.debug_bounds("browser-inspector").unwrap().left()
    );
    assert_eq!(cx.debug_bounds("row-10").unwrap().top(), rows_top);
    view.update(cx, |m, cx| {
        m.limit = 24;
        m.refresh(cx);
    });
    cx.run_until_parked();
    cx.simulate_event(ScrollWheelEvent {
        position: point(px(360.), px(160.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(-700.))),
        ..Default::default()
    });
    let more = cx.debug_bounds("browser-show-more").unwrap();
    assert!(more.left() > px(230.));
    assert!(more.right() < cx.debug_bounds("browser-inspector").unwrap().left());
    click(cx, "browser-show-more", Modifiers::none());
    view.read_with(cx, |m, _| assert_eq!(m.rows.len(), 48));
}

#[gpui::test]
fn sensitive_hits_stay_out_of_cards_and_reveal_only_for_the_current_inspection(
    cx: &mut TestAppContext,
) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("wdrop.sqlite");
    let db = DatabaseWriter::open(&path).unwrap();
    let public = db
        .add_text(&format!("{}\nneedle", "public ".repeat(300)), None)
        .unwrap();
    let sensitive = db
        .add_text(&format!("{}\nneedle", "private ".repeat(300)), None)
        .unwrap();
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute(
            "UPDATE item SET isSensitive = 1 WHERE rowID = ?",
            [sensitive],
        )
        .unwrap();
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut m = ManagementWindow::new(path, false, false, Destination::Manage, window, cx);
        m.layout = Layout::Grid;
        m.shows_inspector = true;
        m.query = "needle".into();
        m.refresh(cx);
        m
    });
    cx.update(|window, _| window.activate_window());
    cx.simulate_resize(size(px(1120.), px(720.)));
    cx.run_until_parked();
    let first = cx.debug_bounds("card-0").unwrap();
    cx.simulate_mouse_move(first.center(), None, Modifiers::none());
    click(cx, "card-0", Modifiers::none());
    assert!(cx.debug_bounds("masked-2").is_some());
    assert!(cx.debug_bounds("text-2").is_none());
    assert!(cx.debug_bounds("inspector-masked").is_some());
    assert!(cx.debug_bounds("inspector-text").is_none());
    view.read_with(cx, |m, _| {
        assert_eq!(m.inspected_item().unwrap().row_id, sensitive);
        assert!(m.browser.cache.get(sensitive).is_none());
        assert_eq!(
            m.browser.cache.get(public).unwrap().text.as_deref(),
            Some("…needle")
        );
    });
    click(cx, "inspector-reveal", Modifiers::none());
    assert!(cx.debug_bounds("inspector-text").is_some());
    assert!(cx.debug_bounds("text-2").is_none());
    view.read_with(cx, |m, _| {
        assert!(
            m.browser
                .inspector
                .detail
                .as_ref()
                .unwrap()
                .text
                .as_ref()
                .unwrap()
                .ends_with("needle")
        )
    });
    click(cx, "card-1", Modifiers::none());
    click(cx, "card-0", Modifiers::none());
    view.read_with(cx, |m, _| {
        assert!(!m.browser.inspector.revealed);
        assert!(m.browser.inspector.detail.is_none());
        assert!(m.browser.cache.get(sensitive).is_none());
    });
    let scroll = cx.debug_bounds("browser-scroll").unwrap();
    cx.simulate_click(scroll.origin + point(px(4.), px(4.)), Modifiers::none());
    view.read_with(cx, |m, _| assert!(m.selected.is_empty()));
    click(cx, "card-1", Modifiers::none());
    connection
        .execute("UPDATE item SET isSensitive = 1 WHERE rowID = ?", [public])
        .unwrap();
    view.update(cx, |m, cx| m.refresh(cx));
    cx.run_until_parked();
    view.read_with(cx, |m, _| {
        assert!(m.inspected_item().unwrap().is_sensitive);
        assert!(m.browser.inspector.detail.is_none());
        assert!(m.browser.cache.get(public).is_none());
    });
}

#[gpui::test]
fn list_images_have_small_thumbnails_and_the_inspector_drops_its_full_image_on_refresh(
    cx: &mut TestAppContext,
) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("wdrop.sqlite");
    let db = DatabaseWriter::open(&path).unwrap();
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(256, 128, image::Rgba([0, 120, 240, 255]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let image = wdrop_persistence::Representation {
        item_index: 0,
        type_id: "public.png".into(),
        data: png.into_inner(),
    };
    let id = db.save_clipboard(&[image], None, None).unwrap().unwrap();
    let connection = rusqlite::Connection::open(&path).unwrap();
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut m = ManagementWindow::new(path, false, false, Destination::Manage, window, cx);
        m.set_section(Section::Clipboard, cx);
        m.layout = Layout::List;
        m.shows_inspector = true;
        m
    });
    cx.simulate_resize(size(px(1120.), px(720.)));
    cx.run_until_parked();
    click(cx, "row-0", Modifiers::none());
    view.read_with(cx, |m, _| {
        let list = &m.browser.cache.get(id).unwrap().media;
        let preview = &m.browser.inspector.detail.as_ref().unwrap().media;
        assert_eq!(
            list.thumbnail.as_ref().unwrap().as_bytes(0).unwrap().len(),
            64 * 32 * 4
        );
        assert_eq!(
            preview
                .thumbnail
                .as_ref()
                .unwrap()
                .as_bytes(0)
                .unwrap()
                .len(),
            256 * 128 * 4
        );
    });
    connection
        .execute("UPDATE item SET isSensitive=1 WHERE rowID=?", [id])
        .unwrap();
    view.update(cx, |m, cx| m.refresh(cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("inspector-masked").is_some());
    view.read_with(cx, |m, _| {
        assert!(m.browser.cache.get(id).is_none());
        assert!(m.browser.inspector.detail.is_none());
    });
}
