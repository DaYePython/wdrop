use super::*;
use crate::cards::file_size;
use QuerySortField::{Category, Date, Kind, Size as ByteSize, Source, Title};
use unicode_segmentation::UnicodeSegmentation;

const FIELDS: [QuerySortField; 6] = [Title, Kind, Category, Source, ByteSize, Date];
pub(super) const MIN_WIDTH: f32 = 530.;

pub(super) fn row_background(index: usize, dark: bool) -> Div {
    div()
        .h(px(ROW))
        .flex_shrink_0()
        .w_full()
        .rounded(px(6.))
        .when(index % 2 == 1, |el| {
            el.bg(rgba(if dark { 0xffffff0a } else { 0x0000000d }))
        })
}

// The pinned heading and each virtual row must use identical column constraints.
fn cell(field: QuerySortField) -> Div {
    let (minimum, ideal) = match field {
        Title => (140., 190.),
        Kind => (48., 76.),
        Category => (64., 99.),
        Source => (72., 121.),
        ByteSize => (58., 80.),
        Date => (120., 137.),
    };
    div()
        .flex()
        .h_full()
        .items_center()
        .min_w(px(minimum))
        .w(px(ideal))
        .when(matches!(field, Title | Source), |el| el.flex_grow())
        .px(px(6.))
        .overflow_hidden()
}

impl ManagementWindow {
    pub(super) fn browser_table(&self, rows: Div, dark: bool, cx: &mut Context<Self>) -> Div {
        let header = div()
            .h(px(HEADER))
            .w_full()
            .flex_shrink_0()
            .flex()
            .px(px(14.))
            .border_b_1()
            .border_color(card_border_color(dark))
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .children(FIELDS.map(|field| {
                let key = match field {
                    Title => "Name",
                    Kind => "Type",
                    Category => "Category",
                    Source => "Source",
                    ByteSize => "Size",
                    Date => match self.section {
                        Section::Clipboard => "Date Copied",
                        Section::RecentlyDeleted => "Date Deleted",
                        _ => "Date Added",
                    },
                };
                let active = self.sort.field == field;
                cell(field)
                    .id(key)
                    .debug_selector(|| format!("sort-{key}"))
                    .gap(px(3.))
                    .cursor_pointer()
                    .rounded(px(4.))
                    .feedback(tab_track_color(dark), 4.)
                    .when(!active, |el| el.text_color(secondary_text_color(dark)))
                    .child(div().truncate().child(self.t(key)))
                    .when(active, |el| {
                        el.child(motion::chevron(self.sort.ascending, 8., 180.))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus);
                            this.sort_by(field, cx);
                        }),
                    )
            }));
        let mut table = div()
            .id("browser-table")
            .size_full()
            .overflow_x_scroll()
            .track_scroll(&self.browser.horizontal)
            .child(
                div()
                    .size_full()
                    .min_w(px(MIN_WIDTH))
                    .flex()
                    .flex_col()
                    .child(header)
                    .child(rows),
            );
        table.style().restrict_scroll_to_axis = Some(true);
        div().size_full().pr(px(GUTTER)).child(table)
    }

    pub(super) fn browser_row(
        &self,
        index: usize,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let item = &self.rows[index];
        let selected = self.selected.contains(&item.row_id);
        let detail = self
            .browser
            .cache
            .get(item.row_id)
            .filter(|_| !item.is_sensitive);
        let icon_color = if selected {
            0xffffff
        } else if dark {
            0xaaaaae
        } else {
            0x717176
        };
        let kind = self.t(&format!("kind.single.{}", item.kind));
        let mut row = row_background(index, dark)
            .px(px(6.))
            .flex()
            .items_center()
            .text_size(px(12.))
            .relative()
            .child(motion::animate(
                "row-selection",
                selected as u8 as f32,
                motion::HOVER,
                move |amount| {
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(6.))
                        .bg(rgb(if dark { 0x235aaf } else { 0x0065cf }))
                        .opacity(amount)
                },
            ))
            .when(selected, |el| el.text_color(rgb(0xffffff)));
        if item.is_sensitive {
            row = row.child(
                cell(Title)
                    .gap(px(8.))
                    .child(symbol("lock.fill", icon_color, 16.))
                    .child(div().truncate().child(self.t("Sensitive content"))),
            );
        } else {
            let image = detail
                .and_then(|row| row.media.thumbnail.clone())
                .filter(|_| item.kind == "image" || item.is_file);
            let icon = match image {
                Some(image) => img(image)
                    .size(px(18.))
                    .flex_shrink_0()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
                None => symbol(kind_symbol(item), icon_color, 18.).into_any_element(),
            };
            let title = if item.title.is_empty() {
                kind.clone()
            } else {
                item.title.clone()
            };
            row = row.child(
                cell(Title)
                    .gap(px(8.))
                    .child(icon)
                    .child(middle_truncated(title)),
            );
        }
        let category = cell(Category).when_some(self.browser_category(item), |el, name| {
            el.child(
                div()
                    .truncate()
                    .rounded_full()
                    .px(px(7.))
                    .line_height(px(18.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .bg(rgba(if selected { 0xffffff2e } else { 0x8e8e931f }))
                    .when(!selected, |el| el.text_color(secondary_text_color(dark)))
                    .child(name),
            )
        });
        let source = cell(Source)
            .gap(px(6.))
            .when_some(self.browser_source(item), |el, name| {
                el.when(
                    item.source_app.as_deref() == Some(wdrop_domain::Item::OTHER_DEVICE_SOURCE),
                    |el| el.child(symbol("iphone", icon_color, 14.)),
                )
                .when_some(
                    detail.and_then(|row| row.media.app_icon.clone()),
                    |el, icon| {
                        el.child(
                            img(icon)
                                .size(px(14.))
                                .flex_shrink_0()
                                .object_fit(ObjectFit::Contain),
                        )
                    },
                )
                .child(div().truncate().child(name))
            });
        let bytes = item
            .byte_size
            .or_else(|| detail.and_then(|row| row.bytes))
            .filter(|b| *b > 0 && !item.is_sensitive);
        row = row
            .child(cell(Kind).child(div().truncate().child(kind)))
            .child(category)
            .child(source)
            .child(
                cell(ByteSize)
                    .text_size(px(11.5))
                    .when_some(bytes, |el, bytes| {
                        el.child(div().truncate().child(file_size(bytes, self.chinese)))
                    }),
            )
            .child(
                cell(Date)
                    .text_size(px(11.5))
                    .child(div().truncate().child(self.browser_date(item, detail))),
            );
        self.browser_item(item.row_id, row, cx)
            .debug_selector(|| format!("row-{index}"))
            .when(!selected, |el| el.feedback(tab_track_color(dark), 6.))
    }
}

// Preserve extensions and URL tails. Measure only the actual name cell after flex layout.
fn middle_truncated(title: String) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            let style = window.text_style();
            let font_size = style.font_size.to_pixels(window.rem_size());
            let shape = |text: &str| {
                window.text_system().shape_line(
                    text.to_owned().into(),
                    font_size,
                    &[style.to_run(text.len())],
                    None,
                )
            };
            let title = title.lines().next().unwrap_or_default();
            let line = shape(title);
            if line.width <= bounds.size.width {
                return line;
            }
            let half = (bounds.size.width - shape("…").width) / 2.;
            let mut end = 0;
            let mut start = title.len();
            for (i, grapheme) in title.grapheme_indices(true) {
                if line.x_for_index(i + grapheme.len()) > half {
                    break;
                }
                end = i + grapheme.len();
            }
            for (i, _) in title.grapheme_indices(true).rev() {
                if i <= end || line.width - line.x_for_index(i) > half {
                    break;
                }
                start = i;
            }
            shape(&format!("{}…{}", &title[..end], &title[start..]))
        },
        |bounds, line, window, cx| {
            let _ = line.paint(bounds.origin, bounds.size.height, window, cx);
        },
    )
    .flex_1()
    .min_w_0()
    .h_full()
}

pub(super) fn kind_symbol(item: &ItemSummary) -> &'static str {
    match item.kind.as_str() {
        "image" => "photo",
        "video" => "film",
        "audio" => "waveform",
        "pdf" => "doc.richtext",
        "document" => "doc.text",
        "spreadsheet" => "tablecells",
        "presentation" => "rectangle.on.rectangle",
        "code" => "chevron.left.forwardslash.chevron.right",
        "archive" => "archivebox",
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
