use wdrop_persistence::{DatabaseReader, DatabaseWriter, Representation};

fn format(item_index: usize, type_id: &str, data: impl Into<Vec<u8>>) -> Representation {
    Representation {
        item_index,
        type_id: type_id.to_owned(),
        data: data.into(),
    }
}

#[test]
fn per_item_text_preserves_url_precedence_original_formats_and_swift_identity() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&path).unwrap();
    let reader = DatabaseReader::open(&path).unwrap();
    let url = format(0, "public.url", " https://example.com/ ");
    let note = format(1, "public.plain-text", "annotation");
    let native = format(2, "public.utf16-plain-text", [0x2d, 0x4e, 0x87, 0x65]);
    let external = format(3, "public.utf16-external-plain-text", [0x00, 0x41]);
    let bom = format(4, "public.utf16-external-plain-text", [0xff, 0xfe, 0x42, 0]);
    let image = format(5, "public.png", [0x89, 0x50, 0x4e, 0x47]);
    let input = [
        note.clone(),
        url.clone(),
        native.clone(),
        external.clone(),
        bom.clone(),
        image.clone(),
    ];
    let id = writer.save_clipboard(&input, None, None).unwrap().unwrap();
    let rows = reader.recent_items("clipboard", 10).unwrap();
    assert_eq!(rows[0].kind, "link");
    assert_eq!(rows[0].title, "https://example.com/");
    let expected = [
        url,
        Representation::plain_text("https://example.com/"),
        note,
        format(1, "public.utf8-plain-text", "annotation"),
        native,
        format(2, "public.utf8-plain-text", "中文"),
        external,
        format(3, "public.utf8-plain-text", "A"),
        bom,
        format(4, "public.utf8-plain-text", "B"),
        image,
    ];
    assert_eq!(
        reader
            .clipboard_export(&rows, false, dir.path())
            .unwrap()
            .formats,
        expected
    );
    assert_eq!(
        writer.save_clipboard(&expected, None, None).unwrap(),
        Some(id)
    );
    let file_url = format(0, "public.url", "file:///tmp/ignored");
    assert_eq!(
        writer.save_clipboard(&[file_url], None, None).unwrap(),
        None
    );
}

#[test]
fn html_only_keeps_original_bytes_and_full_local_text_for_plain_paste() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&path).unwrap();
    let reader = DatabaseReader::open(&path).unwrap();
    let tail = "中".repeat(100_010);
    let markup = format!(
        "<html><head><title>skip</title></head><body><p>会议 <b>纪要</b> &amp; &#x4E2D;文</p><script>skip</script><style>skip</style><pre>  A<!-- note -->\nB\tC  </pre><table><tr><td>A</td><td><p></p></td><td>C</td></tr></table><p>{tail}</p></body></html>"
    );
    let html = format(2, "public.html", markup);
    let text = format!("会议 纪要 & 中文\n  A\nB\tC  \nA\t\tC\n{tail}");
    let id = writer
        .save_clipboard(std::slice::from_ref(&html), None, None)
        .unwrap()
        .expect("HTML-only copy");
    let items = reader.recent_items("clipboard", 1).unwrap();
    assert_eq!(items[0].kind, "richText");
    assert_eq!(items[0].title, "会议 纪要 & 中文");
    assert_eq!(
        reader.search_text(id).unwrap().unwrap().chars().count(),
        100_000
    );
    let full = reader
        .clipboard_export(&items, false, dir.path())
        .unwrap()
        .formats;
    assert_eq!(full[0], html);
    assert_eq!(full[1].item_index, 2);
    let plain = reader
        .clipboard_export(&items, true, dir.path())
        .unwrap()
        .formats;
    assert_eq!(plain, [Representation::plain_text(&text)]);
}

#[cfg(target_os = "macos")]
#[test]
fn rtf_only_recovers_in_order_after_a_failed_save_with_original_source() {
    use chrono::Utc;
    use wdrop_persistence::{AppPaths, ClipboardQueue, PendingClipboardCapture};
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths {
        root: dir.path().join("store"),
    };
    DatabaseWriter::open(&paths.database()).unwrap();
    let db = rusqlite::Connection::open(paths.database()).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_save BEFORE INSERT ON item BEGIN SELECT RAISE(ABORT,'fixture'); END",
    )
    .unwrap();
    let rtf = format(
        0,
        "public.rtf",
        br"{\rtf1\ansi Rich \b text\b0\par Line two}".to_vec(),
    );
    let html = format(1, "public.html", "<b>第二项</b>");
    let now = Utc::now();
    let id = uuid::Uuid::new_v4();
    let queue = ClipboardQueue::new(paths.clone());
    queue
        .enqueue(PendingClipboardCapture {
            capture_id: id,
            captured_at: now,
            formats: vec![rtf.clone(), html.clone()],
            file_paths: Vec::new(),
            source_app: Some("test.writer".into()),
            source_app_name: Some("Writer".into()),
            allow_external_processing: true,
        })
        .unwrap();
    assert!(queue.flush(&Default::default(), now).is_err());
    drop(queue);
    db.execute_batch("DROP TRIGGER fail_save").unwrap();
    let reader = DatabaseReader::open(&paths.database()).unwrap();
    for _ in 0..2 {
        ClipboardQueue::new(paths.clone())
            .flush(&Default::default(), now)
            .unwrap();
    }
    let items = reader.recent_items("clipboard", 10).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, Some(id));
    assert_eq!(items[0].kind, "richText");
    assert_eq!(items[0].title, "Rich text");
    assert_eq!(items[0].source_app.as_deref(), Some("test.writer"));
    assert_eq!(items[0].source_app_name.as_deref(), Some("Writer"));
    assert_eq!(
        reader
            .clipboard_export(&items, false, dir.path())
            .unwrap()
            .formats,
        [
            rtf,
            Representation::plain_text("Rich text\nLine two"),
            html,
            format(1, "public.utf8-plain-text", "第二项"),
        ]
    );
}

#[cfg(target_os = "macos")]
#[test]
fn declared_image_types_replay_in_order_and_format_order_changes_identity() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wdrop.sqlite");
    let writer = DatabaseWriter::open(&path).unwrap();
    let reader = DatabaseReader::open(&path).unwrap();
    let mut formats = [
        format(
            0,
            "public.svg-image",
            "<svg xmlns='http://www.w3.org/2000/svg'/>",
        ),
        format(0, "com.microsoft.bmp", [0x42, 0x4d, 0, 0]),
    ];
    let id = writer
        .save_clipboard(&formats, None, None)
        .unwrap()
        .expect("system image type");
    let rows = reader.recent_items("clipboard", 1).unwrap();
    assert_eq!(rows[0].kind, "image");
    assert_eq!(
        reader
            .clipboard_export(&rows, false, dir.path())
            .unwrap()
            .formats,
        formats
    );
    formats.reverse();
    assert_ne!(
        writer
            .save_clipboard(&formats, None, None)
            .unwrap()
            .unwrap(),
        id
    );
}

const MIB: usize = 1_048_576;

fn enqueue(
    paths: &wdrop_persistence::AppPaths,
    formats: Vec<Representation>,
) -> Result<(), wdrop_persistence::PersistenceError> {
    use wdrop_persistence::{ClipboardQueue, PendingClipboardCapture};
    let queue = ClipboardQueue::new(paths.clone());
    let now = chrono::Utc::now();
    queue.enqueue(PendingClipboardCapture {
        capture_id: uuid::Uuid::new_v4(),
        captured_at: now,
        formats,
        file_paths: vec![],
        source_app: Some("test.editor".into()),
        source_app_name: Some("Editor".into()),
        allow_external_processing: true,
    })?;
    queue.flush(
        &wdrop_domain::RegisteredPreferenceDefaults {
            clipboard_maximum_item_size_mb: 1,
            ..Default::default()
        },
        now,
    )
}

// isPreviewOnly is part of the Swift/GRDB compatibility contract, not ItemSummary.
fn preview_only(paths: &wdrop_persistence::AppPaths, row: i64) -> bool {
    rusqlite::Connection::open(paths.database())
        .unwrap()
        .query_row(
            "SELECT isPreviewOnly FROM item WHERE rowID = ?",
            [row],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn oversized_text_recovers_a_valid_utf8_prefix_under_the_original_limit() {
    use wdrop_persistence::{AppPaths, ClipboardQueue};
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths {
        root: dir.path().join("store"),
    };
    DatabaseWriter::open(&paths.database()).unwrap();
    let db = rusqlite::Connection::open(paths.database()).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_save BEFORE INSERT ON item BEGIN SELECT RAISE(ABORT,'fixture'); END",
    )
    .unwrap();
    let prefix = "中".repeat(349_525);
    let text = format!("{prefix}文");
    assert!(enqueue(&paths, vec![Representation::plain_text(&text)]).is_err());
    db.execute_batch("DROP TRIGGER fail_save").unwrap();
    ClipboardQueue::new(paths.clone())
        .flush(&Default::default(), chrono::Utc::now())
        .unwrap();
    let reader = DatabaseReader::open(&paths.database()).unwrap();
    let items = reader.recent_items("clipboard", 5).unwrap();
    assert_eq!(items.len(), 1);
    let saved = reader
        .clipboard_export(&items, false, dir.path())
        .unwrap()
        .formats;
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].data.len(), MIB - 1);
    assert_eq!(std::str::from_utf8(&saved[0].data).unwrap(), prefix);
    assert!(preview_only(&paths, items[0].row_id));
    // ClipboardEntry read the same private pasteboard fixture with a 1 MiB limit.
    let hash: String = db
        .query_row(
            "SELECT contentHash FROM item WHERE rowID = ?",
            [items[0].row_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        hash,
        "5d5c816585f37b168d8713199551698bac0b6213e215edfc6e809e553f0ddc72"
    );
    let writer = DatabaseWriter::open(&paths.database()).unwrap();
    assert_eq!(
        writer.save_clipboard(&saved, None, None).unwrap(),
        Some(items[0].row_id)
    );
}

#[test]
fn rich_text_shares_the_limit_with_generated_utf8_and_keeps_original_kind() {
    let dir = tempfile::tempdir().unwrap();
    let paths = wdrop_persistence::AppPaths {
        root: dir.path().join("store"),
    };
    let body = "word ".repeat(110_000);
    let markup = format!("<b>{body}</b>");
    enqueue(&paths, vec![format(1, "public.html", markup)]).unwrap();
    let reader = DatabaseReader::open(&paths.database()).unwrap();
    let rows = reader.recent_items("clipboard", 1).unwrap();
    assert_eq!(rows[0].kind, "richText");
    assert!(preview_only(&paths, rows[0].row_id));
    let saved = reader
        .clipboard_export(&rows, false, dir.path())
        .unwrap()
        .formats;
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0], format(1, "public.utf8-plain-text", body));
    let huge = format(
        0,
        "public.html",
        format!("<div><!--{}-->摘要</div>", "x".repeat(MIB)),
    );
    enqueue(&paths, vec![huge.clone()]).unwrap();
    let rows = reader.recent_items("clipboard", 1).unwrap();
    assert_eq!(rows[0].kind, "richText");
    assert!(preview_only(&paths, rows[0].row_id));
    assert_eq!(
        reader
            .clipboard_export(&rows, false, dir.path())
            .unwrap()
            .formats,
        [Representation::plain_text("摘要")]
    );
    let rtf = format(0, "public.rtf", br"{\rtf1 saved}".as_slice());
    let plain = Representation::plain_text("saved");
    enqueue(&paths, vec![huge, rtf.clone(), plain.clone()]).unwrap();
    let rows = reader.recent_items("clipboard", 1).unwrap();
    assert_eq!(rows[0].kind, "richText");
    assert!(!preview_only(&paths, rows[0].row_id));
    assert_eq!(
        reader
            .clipboard_export(&rows, false, dir.path())
            .unwrap()
            .formats,
        [rtf, plain]
    );
}

#[cfg(target_os = "macos")]
#[test]
fn oversized_image_uses_a_bounded_png_only_when_no_full_image_fits() {
    let dir = tempfile::tempdir().unwrap();
    let paths = wdrop_persistence::AppPaths {
        root: dir.path().join("store"),
    };
    // 24-bit uncompressed 2048x256 BMP. No PNG encoder is needed by the fixture.
    let mut bmp = vec![0u8; 54 + 2048 * 256 * 3];
    let size = bmp.len() as u32;
    bmp[..2].copy_from_slice(b"BM");
    for (offset, value) in [(2, size), (10, 54), (14, 40), (18, 2048), (22, 256)] {
        bmp[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    bmp[26] = 1;
    bmp[28] = 24;
    let large = format(0, "com.microsoft.bmp", bmp);
    enqueue(&paths, vec![large.clone()]).unwrap();
    let reader = DatabaseReader::open(&paths.database()).unwrap();
    let rows = reader.recent_items("clipboard", 5).unwrap();
    assert_eq!(rows.len(), 1, "oversized bitmap was discarded");
    assert_eq!(rows[0].kind, "image");
    assert!(preview_only(&paths, rows[0].row_id));
    let mut saved = reader
        .clipboard_export(&rows, false, dir.path())
        .unwrap()
        .formats;
    assert_eq!(saved.len(), 1);
    let png = saved.pop().unwrap();
    assert_eq!(png.type_id, "public.png");
    assert!(png.data.len() <= MIB);
    assert_eq!(&png.data[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(&png.data[16..24], &[0, 0, 4, 0, 0, 0, 0, 128]);

    // This time PNG is an original representation. It must not be re-encoded.
    DatabaseWriter::open(&paths.database())
        .unwrap()
        .clear_clipboard_history(None)
        .unwrap();
    enqueue(&paths, vec![large.clone(), png.clone()]).unwrap();
    let rows = reader.recent_items("clipboard", 5).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(!preview_only(&paths, rows[0].row_id));
    assert_eq!(
        reader
            .clipboard_export(&rows, false, dir.path())
            .unwrap()
            .formats,
        [png]
    );
    // The image preview cannot displace another complete representation.
    let companion = format(0, "public.data", vec![1; MIB - 1]);
    enqueue(&paths, vec![large.clone(), companion]).unwrap();
    let rows = reader.recent_items("clipboard", 1).unwrap();
    let saved = reader
        .clipboard_export(&rows, false, dir.path())
        .unwrap()
        .formats;
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].type_id, "public.data");
    assert!(preview_only(&paths, rows[0].row_id));
    let note = Representation::plain_text("keep the text");
    enqueue(&paths, vec![large, note.clone()]).unwrap();
    let rows = reader.recent_items("clipboard", 1).unwrap();
    assert!(!preview_only(&paths, rows[0].row_id));
    assert_eq!(
        reader
            .clipboard_export(&rows, false, dir.path())
            .unwrap()
            .formats,
        [note]
    );
}

#[test]
fn oversized_text_is_a_fallback_after_retained_formats_for_its_own_item() {
    let dir = tempfile::tempdir().unwrap();
    let paths = wdrop_persistence::AppPaths {
        root: dir.path().join("store"),
    };
    let text = format(1, "public.utf8-plain-text", "中".repeat(349_526));
    let other = format(1, "public.data", [42]);
    let first = Representation::plain_text("abc");
    enqueue(&paths, vec![first.clone(), text, other.clone()]).unwrap();
    let reader = DatabaseReader::open(&paths.database()).unwrap();
    let rows = reader.recent_items("clipboard", 1).unwrap();
    let saved = reader
        .clipboard_export(&rows, false, dir.path())
        .unwrap()
        .formats;
    assert_eq!(saved.len(), 3);
    assert_eq!(saved[0], first);
    assert_eq!(saved[1], other);
    assert_eq!(saved[2].item_index, 1);
    assert_eq!(saved[2].data.len(), MIB - 4);
    assert!(preview_only(&paths, rows[0].row_id));
    // A backup made solely of whitespace does not consume the next item's text.
    let next = format(1, "public.utf8-plain-text", "next");
    enqueue(
        &paths,
        vec![
            Representation::plain_text(&" ".repeat(MIB + 1)),
            next.clone(),
        ],
    )
    .unwrap();
    let rows = reader.recent_items("clipboard", 1).unwrap();
    assert_eq!(rows[0].title, "next");
    assert!(!preview_only(&paths, rows[0].row_id));
    assert_eq!(
        reader
            .clipboard_export(&rows, false, dir.path())
            .unwrap()
            .formats,
        [next]
    );
}
