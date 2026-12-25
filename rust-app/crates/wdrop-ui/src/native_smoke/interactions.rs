use super::*;
use objc2_app_kit::{NSScrollView, NSTextView};
use wdrop_persistence::DatabaseWriter;

fn editor(title: &str) -> Option<Retained<NSView>> {
    NSApplication::sharedApplication(MainThreadMarker::new().unwrap())
        .windows()
        .iter()
        .find(|w| w.isVisible() && w.title().to_string() == title)?
        .contentView()
}

pub(super) async fn test(
    handle: WindowHandle<SheetWindow>,
    panel: &NSWindow,
    paths: &AppPaths,
    cx: &mut AsyncApp,
) {
    let writer = DatabaseWriter::open(&paths.database()).unwrap();
    let db = DatabaseReader::open(&paths.database()).unwrap();
    let (title, save) = handle
        .update(cx, |s, _, _| {
            s.writable = true;
            (s.t("Edit"), s.t("Save"))
        })
        .unwrap();
    let original = vec![
        Representation {
            item_index: 0,
            type_id: "public.rtf".into(),
            data: br"{\rtf1\ansi\b Before}".to_vec(),
        },
        Representation::plain_text("Before"),
    ];
    let (row, id) = writer
        .add_content(&original, Zone::Library, None, None, None)
        .unwrap();
    key(panel, "\u{f702}", 123, true);
    check(
        wait_until(&handle, cx, |s| {
            !s.loading && s.items().first().is_some_and(|i| i.row_id == row)
        })
        .await,
        "Command-left opens Library with rich fixture",
    );
    key(panel, " ", 49, false);
    check(
        wait_until(&handle, cx, |_| {
            editor("Before").is_some() && panel.isKeyWindow()
        })
        .await,
        "Space previews selected item without stealing focus",
    );
    key(panel, "\u{f703}", 124, false);
    check(
        wait_until(&handle, cx, |_| {
            editor("Library text").is_some() && editor("Before").is_none()
        })
        .await,
        "Right updates preview",
    );
    key(panel, "\u{1b}", 53, false);
    check(
        wait_until(&handle, cx, |s| s.shown && editor("Library text").is_none()).await,
        "Escape closes preview before Sheet",
    );
    key(panel, "\u{f702}", 123, false);
    key(panel, "e", 14, true);
    check(
        wait_until(&handle, cx, |_| editor(title).is_some()).await,
        "edit rich text name",
    );
    let content = editor(title).unwrap();
    let name = content
        .subviews()
        .iter()
        .find_map(|v| {
            v.downcast::<objc2_app_kit::NSTextField>()
                .ok()
                .filter(|f| f.isEditable())
        })
        .unwrap();
    name.setStringValue(&NSString::from_str("Custom name"));
    check(press_button(&content, save), "save name alone");
    check(
        wait_until(&handle, cx, |s| {
            s.items()[0].title == "Custom name" && s.items()[0].is_renamed
        })
        .await
            && db.representations(row).unwrap() == original,
        "name changes preserve RTF",
    );
    key(panel, "z", 6, true);
    check(
        wait_until(&handle, cx, |s| {
            s.items()[0].title == "Before" && !s.items()[0].is_renamed
        })
        .await,
        "undo restores automatic title",
    );
    for (before, after) in [
        ("Before", "Temporary"),
        ("Before", "Updated"),
        ("Updated", "Final"),
    ] {
        key(panel, "e", 14, true);
        check(
            wait_until(&handle, cx, |_| editor(title).is_some()).await,
            "Command-E opens native editor",
        );
        let content = editor(title).unwrap();
        let text = content
            .subviews()
            .iter()
            .find_map(|v| {
                v.downcast_ref::<NSScrollView>()?
                    .documentView()?
                    .downcast::<NSTextView>()
                    .ok()
            })
            .unwrap();
        check(
            text.string().to_string() == before,
            "editor loads original plain representation",
        );

        text.setString(&NSString::from_str(after));
        check(press_button(&content, save), "Save edits");
        check(
            wait_until(&handle, cx, |s| {
                s.shown && panel.isKeyWindow() && s.items()[0].title == after
            })
            .await
                && db.representations(row).unwrap() == [Representation::plain_text(after)],
            "changed text saves as plain and restores Sheet focus",
        );
        if after == "Temporary" {
            key(panel, "z", 6, true);
            check(
                wait_until(&handle, cx, |s| s.items()[0].kind == "richText").await
                    && db.representations(row).unwrap() == original,
                "Undo restores original RTF bytes, type and order",
            );
        }
    }
    key(panel, "z", 6, true);
    check(
        wait_until(&handle, cx, |s| s.items()[0].title == "Updated").await,
        "Command-Z undoes the latest edit",
    );
    let rewrite = |body: &str| {
        writer
            .mutate_library(
                &[(row, id)],
                wdrop_persistence::ManagementAction::EditText(body.to_owned()),
            )
            .unwrap()
    };
    key(panel, "e", 14, true);
    check(
        wait_until(&handle, cx, |_| editor(title).is_some()).await,
        "editor open for conflicting save",
    );
    let content = editor(title).unwrap();
    let text = content
        .subviews()
        .iter()
        .find_map(|v| {
            v.downcast_ref::<NSScrollView>()?
                .documentView()?
                .downcast::<NSTextView>()
                .ok()
        })
        .unwrap();
    text.setString(&NSString::from_str("Updated\nlocal draft"));
    rewrite("Updated\nother saved body");
    check(press_button(&content, save), "attempt to save stale edit");
    check(
        wait_until(&handle, cx, |s| {
            s.dialog_task.is_none() && !s.mutation_busy && panel.isKeyWindow()
        })
        .await
            && db.representations(row).unwrap()
                == [Representation::plain_text("Updated\nother saved body")],
        "Save preserves another edit with the same title",
    );
    key(panel, "e", 14, true);
    check(
        wait_until(&handle, cx, |_| editor(title).is_some()).await,
        "reopen latest version",
    );
    let content = editor(title).unwrap();
    let text = content
        .subviews()
        .iter()
        .find_map(|v| {
            v.downcast_ref::<NSScrollView>()?
                .documentView()?
                .downcast::<NSTextView>()
                .ok()
        })
        .unwrap();
    text.setString(&NSString::from_str("Stable\nmy change"));
    check(press_button(&content, save), "save before conflicting undo");
    check(
        wait_until(&handle, cx, |s| {
            s.items()[0].title == "Stable" && panel.isKeyWindow()
        })
        .await,
        "saved body visible",
    );
    rewrite("Stable\nnewer change");
    key(panel, "z", 6, true);
    check(
        wait_until(&handle, cx, |s| s.undo.is_none() && !s.mutation_busy).await
            && db.representations(row).unwrap()
                == [Representation::plain_text("Stable\nnewer change")],
        "Undo preserves another edit with the same title",
    );
    // One red pixel on an isolated Library card.
    let (picture, _) = writer
        .add_content(
            &[Representation {
                item_index: 0,
                type_id: "public.png".into(),
                data: vec![
                    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0,
                    0, 1, 8, 2, 0, 0, 0, 144, 119, 83, 222, 0, 0, 0, 12, 73, 68, 65, 84, 120, 156,
                    99, 248, 207, 192, 0, 0, 3, 1, 1, 0, 201, 254, 146, 239, 0, 0, 0, 0, 73, 69,
                    78, 68, 174, 66, 96, 130,
                ],
            }],
            Zone::Library,
            None,
            None,
            None,
        )
        .unwrap();
    let resize = |cx: &mut AsyncApp, size: &str| {
        Platform::set_preference_string(wdrop_domain::PreferenceKey::SHEET_CARD_SIZE, size);
        handle
            .update(cx, |s, w, cx| s.show(Platform::opening_sheet_tab(), w, cx))
            .unwrap();
    };
    Platform::set_preference_string(wdrop_domain::PreferenceKey::SHEET_DEFAULT_TAB, "lastUsed");
    for (size, height) in [("small", 280.), ("large", 362.), ("medium", 316.)] {
        key(panel, "\u{1b}", 53, false);
        check(
            wait_until(&handle, cx, |s| !s.shown && !panel.isVisible()).await,
            "dismiss before switching card size",
        );
        resize(cx, size);
        check(
            wait_until(&handle, cx, |s| {
                !s.loading
                    && s.browse.scope == Scope::Library
                    && s.items().first().is_some_and(|i| i.row_id == picture)
                    && panel.isKeyWindow()
                    && panel.frame().size.height == height
            })
            .await,
            &format!("{size} cards and last-used Library tab"),
        );
    }
    key(panel, " ", 49, false);
    check(
        wait_until(&handle, cx, |sheet| {
            image_scroll(sheet).is_some_and(|v| v.allowsMagnification())
        })
        .await,
        "image preview allows magnification",
    );
    let scroll = handle
        .read_with(cx, |s, _| image_scroll(s))
        .unwrap()
        .unwrap();
    let preview = scroll.window().unwrap();
    key(&preview, "=", 24, true);
    check(scroll.magnification() == 1.25, "image preview zooms in");
    key(&preview, "-", 27, true);
    check(scroll.magnification() == 1., "image preview zooms out");
    scroll.setMagnification(2.);
    check(scroll.magnification() == 2., "zoom to 200 percent");
    key(&preview, "0", 29, true);
    check(scroll.magnification() == 1., "image preview fits to window");
    key(&preview, "\u{1b}", 53, false);
    check(
        wait_until(&handle, cx, |s| {
            s.shown && image_scroll(s).is_none() && panel.isKeyWindow()
        })
        .await,
        "dismiss image preview and restore Sheet focus",
    );
    key(panel, "\t", 48, false);
    check(
        wait_until(&handle, cx, |s| !s.loading && s.items().len() == 5).await,
        "return to Clipboard",
    );
}
