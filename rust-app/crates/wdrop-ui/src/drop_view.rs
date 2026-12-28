use super::*;
use gpui::{Div, FontWeight, Rgba, div, rgb, rgba};

fn mode_symbol(mode: StorageMode) -> &'static str {
    match mode {
        StorageMode::Reference => "arrow.turn.up.right",
        StorageMode::Copy => "doc.on.doc",
        StorageMode::Moved => "scissors",
    }
}

fn mode_color(mode: StorageMode) -> Rgba {
    if mode == StorageMode::Moved {
        rgb(0xff9500)
    } else {
        rgb(0x007aff)
    }
}

impl DropSession {
    fn redirected(&self) -> bool {
        self.selection.target == Some(DropTarget::Shelf)
            && self.selection.storage == Some(StorageMode::Moved)
    }

    fn file_controls(&self) -> bool {
        self.hover.files > 0 || !self.hover.supported
    }
}

impl SheetWindow {
    pub(super) fn drop_view(&self, session: &DropSession, dark: bool, window: &Window) -> Div {
        let viewport = window.viewport_size();
        let layout = DropLayout::new(
            viewport.width.into(),
            viewport.height.into(),
            session.collections.len(),
        );
        let mut library = div()
            .flex()
            .flex_col()
            .w(px(layout.width))
            .gap(px(DropLayout::COLLECTION_GAP))
            .child(self.drop_panel(session, false, dark, layout.library_height));
        if !session.collections.is_empty() {
            let mut folders = div()
                .flex()
                .justify_center()
                .gap(px(DropLayout::COLLECTION_GAP));
            for (index, (id, name, color)) in session.collections.iter().enumerate() {
                let active = session.selection.target == Some(DropTarget::Collection(*id));
                let tint = rgb(management::folder_color(color));
                folders = folders.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(5.))
                        .w(px(layout.collection_width))
                        .debug_selector(move || format!("drop-folder-{index}"))
                        .h(px(DropLayout::COLLECTION_HEIGHT))
                        .px(px(6.))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(if active { tint } else { tab_track_color(dark) })
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .when(active, |item| {
                            item.text_color(rgb(0xffffff))
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .child(tinted_symbol(
                            if active { "folder.fill" } else { "folder" },
                            if active { rgb(0xffffff) } else { tint },
                            15.,
                        ))
                        .child(div().min_w_0().truncate().child(name.clone())),
                );
            }
            library = library.child(folders);
        }
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .pb(px(16.))
            .w_full()
            .child(self.drop_header(&session.hover, dark))
            .child(
                div()
                    .flex()
                    .gap(px(DropLayout::GAP))
                    .h(px(layout.height))
                    .flex_shrink_0()
                    .child(div().w(px(layout.width)).child(self.drop_panel(
                        session,
                        true,
                        dark,
                        layout.height,
                    )))
                    .child(library),
            )
            .child(self.drop_indicator(session, dark, viewport.width.into()))
    }

    fn drop_header(&self, hover: &Hover, dark: bool) -> Div {
        let count = hover.files + hover.promised;
        let title = if count > 0 {
            if self.chinese {
                self.t("Dragging ^[%lld file](inflect: true)")
                    .replace("%lld", &count.to_string())
            } else if count == 1 {
                "Dragging 1 file".into()
            } else {
                format!("Dragging {count} files")
            }
        } else if !hover.supported {
            match (self.chinese, hover.name.as_deref()) {
                (true, Some("File Explorer")) => "正在拖入文件",
                (false, Some("File Explorer")) => "Dragging files",
                (true, _) => "正在拖入",
                (false, _) => "Dragging",
            }
            .to_owned()
        } else if hover.image {
            self.t("Dragging an image").to_owned()
        } else {
            self.t("Dragging text").to_owned()
        };
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(4.))
            .h(px(30.))
            .flex_shrink_0()
            .text_size(px(13.))
            .text_color(secondary_text_color(dark))
            .child(
                div()
                    .text_color(primary_text_color(dark))
                    .font_weight(FontWeight::BOLD)
                    .child(title),
            )
            .when_some(hover.name.as_deref(), |header, name| {
                let source = if self.chinese && name == "File Explorer" {
                    "文件资源管理器"
                } else {
                    name
                };
                header.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(self.t("(from %@)").replace("%@", source)),
                )
            })
            .child(div().flex_1())
            .child(self.t("Press Esc before releasing to cancel"))
    }

    fn drop_panel(&self, session: &DropSession, shelf: bool, dark: bool, height: f32) -> Div {
        let (target, icon, title, subtitle) = if shelf {
            (
                DropTarget::Shelf,
                "tray.and.arrow.down",
                "Add to Shelf",
                "Temporary, gone when you're done",
            )
        } else {
            (
                DropTarget::Library,
                "archivebox",
                "Pin to Library",
                "Kept until you delete it",
            )
        };
        let redirected = session.redirected();
        let active = if redirected {
            !shelf
        } else {
            session.selection.target == Some(target)
        };
        let accent = rgb(if dark { 0x0a84ff } else { 0x007aff });
        let mut panel = div()
            .debug_selector(move || {
                if shelf {
                    "drop-shelf".into()
                } else {
                    "drop-library".into()
                }
            })
            .relative()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .w_full()
            .h(px(height))
            .flex_shrink_0()
            .gap(px(4.))
            .rounded(px(18.))
            .child(motion::animate(
                ("drop-hot", shelf as usize),
                active as u8 as f32,
                motion::SNAPPY,
                move |amount| {
                    let normal = rgba(if dark { 0xffffff0d } else { 0xffffff6b });
                    let border = rgba(if dark { 0xebebf54d } else { 0x3c3c434d });
                    let inset = motion::distance(-0.015 * height * amount);
                    div()
                        .absolute()
                        .inset(px(inset))
                        .rounded(px(18.))
                        .border(px(1.5))
                        .when(!active, |tile| tile.border_dashed())
                        .when(active, |tile| tile.shadow_sm())
                        .bg(motion::mix(normal, rgba(0x007aff1f), amount))
                        .border_color(motion::mix(border, accent, amount))
                },
            ))
            .child(div().mb(px(4.)).child(sized_symbol(
                icon,
                if active {
                    accent
                } else {
                    secondary_text_color(dark)
                },
                32.,
                if active { 29. } else { 28. },
                SymbolWeight::Regular,
            )))
            .child(
                div()
                    .text_size(px(17.))
                    .line_height(px(21.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.t(title)),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(15.))
                    .text_color(secondary_text_color(dark))
                    .child(self.t(subtitle)),
            );
        if active
            && session.file_controls()
            && let Some(mode) = session.selection.storage
        {
            let text = if redirected {
                "Cut files go here"
            } else {
                menus::storage_key(mode)
            };
            panel = panel.child(
                div()
                    .absolute()
                    .top(px(10.))
                    .right(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .h(px(22.))
                    .px(px(9.))
                    .rounded_full()
                    .text_color(rgb(0xffffff))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .bg(if redirected { accent } else { mode_color(mode) })
                    .child(tinted_symbol(mode_symbol(mode), rgb(0xffffff), 13.))
                    .child(self.t(text)),
            );
        }
        panel
    }

    fn drop_indicator(&self, session: &DropSession, dark: bool, width: f32) -> Div {
        let secondary = secondary_text_color(dark);
        let row = div()
            .debug_selector(|| "drop-indicator".into())
            .h(px(34.))
            .w_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(14.))
            .px(px(4.))
            .text_size(px(12.))
            .text_color(secondary);
        if !session.file_controls() {
            let caption = if session.hover.promised > 0 {
                "These files come from another app, so wdrop saves a copy."
            } else {
                "Text and web images have no original file, so wdrop always saves a copy."
            };
            return row.justify_center().child(self.t(caption));
        }
        let primary = primary_text_color(dark);
        let compact = width < 960.;
        let pill = motion::Pill::default();
        let mut track = div()
            .id("drop-storage")
            .relative()
            .child(pill.background(selected_tab_color(dark), motion::BADGE))
            .flex()
            .flex_shrink_0()
            .gap(px(2.))
            .rounded_full()
            .bg(tab_track_color(dark))
            .p(px(3.));
        for mode in [
            StorageMode::Reference,
            StorageMode::Copy,
            StorageMode::Moved,
        ] {
            let selected = session.selection.storage == Some(mode);
            let tint = match (selected, mode) {
                (true, StorageMode::Moved) => mode_color(mode),
                (true, _) => primary,
                _ => secondary,
            };
            track = track.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(28.))
                    .rounded_full()
                    .px(px(if compact { 7. } else { 14. }))
                    .text_color(tint)
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .when(selected, |part| {
                        part.relative()
                            .child(pill.anchor())
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(tinted_symbol(mode_symbol(mode), tint, 15.))
                    .child(self.t(menus::storage_key(mode))),
            );
        }
        let mut keys = div()
            .flex()
            .flex_shrink_0()
            .gap(px(10.))
            .text_size(px(11.5));
        for (key, mode) in [
            ("Ctrl", StorageMode::Copy),
            ("Shift", StorageMode::Moved),
            ("Ctrl+Shift", StorageMode::Reference),
        ] {
            let pressed = session.selection.shortcut == Some(mode);
            keys = keys.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .when(pressed, |key| {
                        key.font_weight(FontWeight::SEMIBOLD).text_color(primary)
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .px(px(6.))
                            .h(px(20.))
                            .rounded(px(5.))
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(10.5))
                            .text_color(primary)
                            .bg(tab_track_color(dark))
                            .border(px(0.5))
                            .border_color(card_border_color(dark))
                            .when(pressed, |cap| {
                                cap.text_color(rgb(0xffffff)).bg(mode_color(mode))
                            })
                            .child(key),
                    )
                    .child(self.t(menus::storage_key(mode))),
            );
        }
        let (title, detail) = match session.selection.storage {
            Some(_) if session.redirected() => (
                "Cut · goes to the library",
                " · Cut files aren't cleaned up with the shelf",
            ),
            Some(StorageMode::Reference) => (
                "storage.reference",
                " · The original stays put; wdrop remembers where it is",
            ),
            Some(StorageMode::Copy) => (
                "storage.copy",
                " · A separate copy; the original isn't touched",
            ),
            Some(StorageMode::Moved) => (
                "storage.cut",
                " · The file moves into the library; you can put it back",
            ),
            None => (
                "",
                "Drop on a target above. The shelf keeps a reference; the library keeps a copy.",
            ),
        };
        row.child(track)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .overflow_hidden()
                    .when(!title.is_empty(), |caption| {
                        caption.child(
                            div()
                                .flex_shrink_0()
                                .font_weight(FontWeight::BOLD)
                                .text_color(primary)
                                .child(self.t(title)),
                        )
                    })
                    .child(div().min_w_0().truncate().child(self.t(detail))),
            )
            .when(width >= 680., |row| row.child(keys))
    }
}
