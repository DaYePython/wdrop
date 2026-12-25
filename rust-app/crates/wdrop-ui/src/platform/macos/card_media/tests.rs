use super::*;
use gpui::{Modifiers, TestAppContext, point, size};
use image::{Delay, Rgba, codecs::gif::GifEncoder};
use std::{fs, time::Duration};
use wdrop_domain::StorageMode;
use wdrop_persistence::{DatabaseWriter, Representation};

fn gif() -> Vec<u8> {
    let mut bytes = Vec::new();
    let frames = [([255, 0, 0, 255], 60), ([0, 0, 255, 255], 130)].map(|(color, delay)| {
        Frame::from_parts(
            RgbaImage::from_pixel(512, 256, Rgba(color)),
            0,
            0,
            Delay::from_numer_denom_ms(delay, 1),
        )
    });
    GifEncoder::new(&mut bytes).encode_frames(frames).unwrap();
    bytes
}

fn apng() -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 32, 16);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_animated(2, 0).unwrap();
    let mut writer = encoder.write_header().unwrap();
    for (color, delay) in [([255, 0, 0, 255], 60), ([0, 0, 255, 255], 130)] {
        writer.set_frame_delay(delay, 1000).unwrap();
        writer.write_image_data(&color.repeat(32 * 16)).unwrap();
    }
    writer.finish().unwrap();
    bytes
}

fn assert_frames(mut source: image_source::ImageSource) {
    for (blue, ms) in [(false, 60), (true, 130), (false, 60)] {
        let (bitmap, duration, _) = source.next(24).unwrap();
        let image = bitmap.render().unwrap();
        let bgra = image.as_bytes(0).unwrap();
        assert_eq!(bgra.len(), 24 * 12 * 4);
        assert_eq!(bgra[0] > bgra[2], blue);
        assert!(
            duration.abs_diff(Duration::from_millis(ms)) < Duration::from_micros(1),
            "{duration:?}"
        );
    }
}

#[test]
fn imageio_loops_gif_apng_and_webp_at_their_original_delays() {
    for bytes in [gif(), apng(), sample_webp()] {
        assert_frames(image_source::ImageSource::from_data(bytes).unwrap());
    }
}

#[test]
fn mislabeled_references_and_extensionless_library_blobs_use_the_first_frame() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store/wdrop.sqlite");
    let db = DatabaseWriter::open(&path).unwrap();
    let file = dir.path().join("animation.jpg");
    let bytes = gif();
    fs::write(&file, &bytes).unwrap();
    for (zone, storage) in [
        (Zone::Shelf, StorageMode::Reference),
        (Zone::Library, StorageMode::Copy),
    ] {
        db.import_files(std::slice::from_ref(&file), zone, storage, None)
            .unwrap();
        let item = DatabaseReader::open(&path)
            .unwrap()
            .recent_items(zone.as_db_value(), 1)
            .unwrap()
            .remove(0);
        let media = load(&path, &item);
        let poster = media.thumbnail.as_ref().unwrap().as_bytes(0).unwrap();
        assert_eq!(poster.len(), 240 * 120 * 4);
        assert!(poster[2] > 230 && poster[0] < 20);
        assert_frames(media.animation.unwrap().open().unwrap());
        let large = large_poster(&path, &item).unwrap();
        assert_eq!(large.pixels, Some((512, 256)));
        assert!(large.animation.is_some());
    }
    assert_eq!(fs::read(file).unwrap(), bytes);
    let file = dir.path().join("animation.APNG");
    fs::write(&file, apng()).unwrap();
    let row = db
        .import_files(&[file], Zone::Shelf, StorageMode::Reference, None)
        .unwrap();
    let sql = Connection::open(&path).unwrap();
    sql.execute("UPDATE item SET kind='file' WHERE rowID=?", [row])
        .unwrap();
    let item = DatabaseReader::open(&path)
        .unwrap()
        .recent_items("shelf", 2)
        .unwrap()
        .into_iter()
        .find(|item| item.row_id == row)
        .unwrap();
    assert_frames(
        large_poster(&path, &item)
            .unwrap()
            .animation
            .unwrap()
            .open()
            .unwrap(),
    );
}

fn mixed(db: &DatabaseWriter) -> i64 {
    let mut png = std::io::Cursor::new(Vec::new());
    RgbaImage::from_pixel(64, 32, Rgba([0, 255, 0, 255]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let first = Representation {
        item_index: 0,
        type_id: "public.png".into(),
        data: png.into_inner(),
    };
    let alternate = Representation {
        item_index: 0,
        type_id: "com.compuserve.gif".into(),
        data: gif(),
    };
    db.save_clipboard(&[first, alternate], None, None)
        .unwrap()
        .unwrap()
}

#[test]
fn alternate_formats_stay_with_the_first_picture_and_respect_preview_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wdrop.sqlite");
    let db = DatabaseWriter::open(&path).unwrap();
    let row = mixed(&db);
    let item = DatabaseReader::open(&path)
        .unwrap()
        .recent_items("clipboard", 1)
        .unwrap()
        .remove(0);
    let media = load(&path, &item);
    let animation = media.animation.unwrap();
    assert_frames(animation.open().unwrap());
    assert_eq!(media.thumbnail.unwrap().as_bytes(0).unwrap()[1], 255);
    let sql = Connection::open(&path).unwrap();
    sql.execute("UPDATE item SET isPreviewOnly=1 WHERE rowID=?", [row])
        .unwrap();
    assert!(animation.open().is_none());
    assert!(load(&path, &item).animation.is_none());
    sql.execute("UPDATE item SET isPreviewOnly=0 WHERE rowID=?", [row])
        .unwrap();
    sql.execute(
        "UPDATE representation SET itemIndex=1 WHERE itemRowID=? AND position=1",
        [row],
    )
    .unwrap();
    assert!(load(&path, &item).animation.is_none());
    assert!(animation.open().is_none());
    sql.execute(
        "UPDATE representation SET itemIndex=0,data=X'0001' WHERE itemRowID=? AND position=1",
        [row],
    )
    .unwrap();
    assert!(animation.open().is_none());
    assert!(load(&path, &item).thumbnail.is_some());
}

#[gpui::test]
fn sheet_restarts_hover_delay_and_keeps_the_poster(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let database = dir.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&database).unwrap();
    let row = mixed(&writer);
    let player = std::rc::Rc::new(std::cell::RefCell::new(None));
    let observed = player.clone();
    cx.update(|app| {
        app.observe_new::<playback::Player>(move |_, _, cx| {
            observed.replace(Some(cx.weak_entity()));
        })
        .detach()
    });
    cx.update(crate::TextInput::bind_keys);
    let (view, cx) = cx.add_window_view(|window, cx| {
        crate::SheetWindow::new(
            database,
            Zone::Clipboard,
            wdrop_domain::SheetCardSize::Medium,
            false,
            window,
            cx,
        )
    });
    cx.simulate_resize(size(px(1440.), px(316.)));
    cx.run_until_parked();
    let poster = view.read_with(cx, |s, _| s.media[&row].1.thumbnail.clone().unwrap());
    let card = cx.debug_bounds("card-0").unwrap().center();
    let outside = point(px(1.), px(1.));
    for (position, ms, playing) in [
        (card, 800, false),
        (outside, 100, false),
        (card, 999, false),
        (card, 1, true),
        (outside, 300, false),
    ] {
        cx.simulate_mouse_move(position, None, Modifiers::none());
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(ms));
        cx.run_until_parked();
        let active = player.borrow().as_ref().and_then(|handle| handle.upgrade());
        assert_eq!(active.is_some(), position == card);
        assert_eq!(
            active.is_some_and(|p| p.read_with(cx, |p, _| p.frame.is_some())),
            playing,
            "after {ms}ms"
        );
    }
    view.read_with(cx, |s, _| {
        assert!(Arc::ptr_eq(
            &poster,
            s.media[&row].1.thumbnail.as_ref().unwrap()
        ))
    });
}
