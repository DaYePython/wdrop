use super::{Layout, ManagementWindow, Section, intelligence, symbol};
use crate::motion::{self, Feedback};
use crate::{
    CardLayout, Platform, card_border_color, cards::Card, secondary_text_color, tab_track_color,
};
use chrono::{DateTime, Local, Utc};
use gpui::{
    AnyElement, AvailableSpace, Bounds, Context, DispatchPhase, Div, FontWeight, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels, ScrollHandle, Size, Stateful,
    StyledImage, Window, canvas, div, img, point, prelude::*, px, rgb, rgba,
};
use std::ops::Range;
use wdrop_domain::{PreferenceKey, SearchHighlight, SheetCardSize};
use wdrop_persistence::{ItemSummary, QuerySortField};

mod inspector;
mod loader;
mod table;
#[cfg(test)]
mod tests;

const INSPECTOR: f32 = 268.;
const GUTTER: f32 = 16.;
const PADDING: f32 = 20.;
const GAP: f32 = 18.;
const HEADER: f32 = 28.;
const ROW: f32 = 28.;
const MORE: f32 = 44.;
const GRID_OVERSCAN_ROWS: usize = 1;
const LIST_OVERSCAN_ROWS: usize = 6;

#[derive(Default)]
pub(super) struct Browser {
    scroll: ScrollHandle,
    horizontal: ScrollHandle,
    drag: Option<Pixels>,
    hovered: Option<i64>,
    size: SheetCardSize,
    highlight: Option<SearchHighlight>,
    cache: loader::Cache,
    inspector: loader::Inspector,
}

// Layout and loading share the same viewport, including partial rows at either edge.
struct Viewport {
    columns: usize,
    stride: f32,
    inset: f32,
    width: f32,
    height: f32,
    content: f32,
    offset: f32,
    visible: Range<usize>,
}

impl Viewport {
    fn new(manager: &ManagementWindow, size: Size<Pixels>) -> Self {
        let card = CardLayout::from(manager.browser.size);
        let width = (f32::from(size.width) - GUTTER).max(0.);
        let height = f32::from(size.height);
        let (columns, stride, inset, height) = match manager.layout {
            Layout::Grid => {
                let columns = ((width - 2. * PADDING + GAP) / (card.width + GAP)) as usize;
                (columns.max(1), card.height + GAP, PADDING, height)
            }
            Layout::List => (1, ROW, 0., (height - HEADER).max(0.)),
        };
        let count = manager.rows.len();
        let mut content = count.div_ceil(columns) as f32 * stride;
        if manager.layout == Layout::Grid {
            content += 2. * inset - GAP;
        }
        if manager.total > count as u64 {
            content += MORE;
        }
        let offset =
            (-f32::from(manager.browser.scroll.offset().y)).clamp(0., (content - height).max(0.));
        let overscan = match manager.layout {
            Layout::Grid => GRID_OVERSCAN_ROWS,
            Layout::List => LIST_OVERSCAN_ROWS,
        };
        let first = (((offset - inset) / stride).floor() as usize).saturating_sub(overscan);
        let end = (((offset + height - inset) / stride).ceil() as usize)
            .saturating_add(overscan)
            .min(count.div_ceil(columns));
        Self {
            columns,
            stride,
            inset,
            width,
            height,
            content,
            offset,
            visible: (first * columns).min(count)..(end * columns).min(count),
        }
    }
}

impl ManagementWindow {
    pub(super) fn reset_browser(&mut self, scroll_top: bool, cx: &mut Context<Self>) {
        self.browser.clear_previews(cx);
        self.browser.size = Platform::sheet_card_size();
        self.browser.highlight = SearchHighlight::new(&self.query);
        self.browser.hovered = None;
        self.browser.drag = None;
        if scroll_top {
            self.browser.scroll.set_offset(Default::default());
            self.browser.horizontal.set_offset(Default::default());
        }
        cx.notify();
    }

    pub(super) fn browser_content(&self, dark: bool, cx: &mut Context<Self>) -> AnyElement {
        // The inspector, filter chips and selection bar can all resize this space.
        // Lay out just the visible rows once GPUI has measured the actual content area.
        let view = cx.weak_entity();
        canvas(
            cx.processor(move |this, bounds: Bounds<Pixels>, window, cx| {
                let mut body = this
                    .browser_view(bounds.size, dark, window, cx)
                    .into_any_element();
                body.prepaint_as_root(
                    bounds.origin,
                    bounds.size.map(AvailableSpace::Definite),
                    window,
                    cx,
                );
                (body, this.browser.drag)
            }),
            move |_, (mut body, drag), window, cx| {
                body.paint(window, cx);
                if let Some(grab) = drag {
                    let target = view.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture && event.dragging() {
                            let _ = target.update(cx, |this, cx| {
                                this.scroll_browser(event.position.y, grab, cx)
                            });
                        }
                    });
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                            let _ = view.update(cx, |this, cx| {
                                this.browser.drag = None;
                                cx.notify();
                            });
                        }
                    });
                }
            },
        )
        .w_full()
        .flex_1()
        .min_h_0()
        .into_any_element()
    }

    fn browser_view(
        &mut self,
        mut size: Size<Pixels>,
        dark: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let inspector = motion::value(
            window,
            cx,
            "inspector",
            self.shows_inspector as u8 as f32,
            motion::BADGE,
        )
        .clamp(0., 1.);
        let inspector_width = px(INSPECTOR * inspector);
        size.width -= inspector_width;
        let progress = motion::changed(
            window,
            cx,
            "browser-results",
            (self.displayed.clone(), self.layout, self.error.is_some()),
            false,
        );
        if !window.is_window_active() {
            self.browser.drag = None;
        }
        if self.shows_inspector || inspector == 0. || self.browser.inspector.revealed {
            self.sync_inspector(window, cx);
        }
        let mut main = div()
            .opacity(progress)
            .relative()
            .h_full()
            .flex_1()
            .min_w_0()
            .overflow_hidden();
        if let Some(error) = &self.error {
            main = main.child(self.empty_panel(error, dark));
        } else if self.rows.is_empty() {
            if self.loading {
                main = main
                    .flex()
                    .justify_center()
                    .items_center()
                    .child(symbol("ellipsis", 0x919195, 24.));
            } else {
                main = main.child(self.empty_panel(&self.empty_message(), dark));
            }
        } else {
            let viewport = Viewport::new(self, size);
            self.load_visible(viewport.visible.clone(), window, cx);
            let rows = self.browser_rows(&viewport, dark, cx);
            main = main.child(match self.layout {
                Layout::Grid => rows,
                Layout::List => self.browser_table(rows, dark, cx),
            });
            if viewport.content > viewport.height && viewport.height > 0. {
                main = main.child(self.browser_scrollbar(&viewport, dark, cx));
            }
        }
        div().size_full().flex().overflow_hidden().child(main).when(
            self.shows_inspector || inspector > 0.,
            |body| {
                body.child(
                    div()
                        .relative()
                        .w(inspector_width)
                        .h_full()
                        .flex_shrink_0()
                        .overflow_hidden()
                        .opacity(inspector)
                        .child(self.browser_inspector(dark, cx))
                        .when(!self.shows_inspector, |slot| {
                            slot.child(div().absolute().inset_0().occlude())
                        }),
                )
            },
        )
    }

    fn browser_rows(&self, viewport: &Viewport, dark: bool, cx: &mut Context<Self>) -> Div {
        let first = viewport.visible.start / viewport.columns;
        let top = viewport.inset + first as f32 * viewport.stride;
        let mut visible = div()
            .absolute()
            .top(px(top))
            .left_0()
            .w_full()
            .flex()
            .flex_col();
        match self.layout {
            Layout::Grid => {
                let width = viewport.columns as f32
                    * (CardLayout::from(self.browser.size).width + GAP)
                    - GAP;
                visible = visible.items_center().gap(px(GAP));
                for start in viewport.visible.clone().step_by(viewport.columns) {
                    let end = (start + viewport.columns).min(self.rows.len());
                    visible =
                        visible.child(div().w(px(width)).flex().gap(px(GAP)).children(
                            (start..end).map(|index| self.browser_card(index, dark, cx)),
                        ));
                }
            }
            Layout::List => {
                visible = visible.px(px(8.)).children(
                    viewport
                        .visible
                        .clone()
                        .map(|index| self.browser_row(index, dark, cx)),
                );
                if self.total == self.rows.len() as u64 && viewport.content < viewport.height {
                    let visible_slots = (viewport.height / ROW).floor() as usize;
                    visible = visible.children(
                        (self.rows.len()..visible_slots)
                            .map(|index| table::row_background(index, dark)),
                    );
                }
            }
        }
        let mut content = div()
            .relative()
            .w_full()
            .h(px(viewport.content))
            .flex_shrink_0()
            .child(visible);
        if self.total > self.rows.len() as u64
            && viewport.offset + viewport.height > viewport.content - MORE
        {
            let left = if self.layout == Layout::List {
                (-f32::from(self.browser.horizontal.offset().x))
                    .clamp(0., (table::MIN_WIDTH - viewport.width).max(0.))
            } else {
                0.
            };
            content = content.child(
                div()
                    .absolute()
                    .bottom_0()
                    .left(px(left))
                    .w(px(viewport.width))
                    .h(px(MORE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        self.action_button(
                            self.t("Show More"),
                            dark,
                            cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                window.focus(&this.focus);
                                if !this.loading {
                                    this.show_more(cx);
                                }
                            }),
                        )
                        .debug_selector(|| "browser-show-more".into()),
                    ),
            );
        }
        let mut scroll = div()
            .id("management-items-scroll")
            .debug_selector(|| "browser-scroll".into())
            .w_full()
            .h(px(viewport.height))
            .overflow_y_scroll()
            .track_scroll(&self.browser.scroll)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus);
                    this.selected.clear();
                    this.anchor = None;
                    cx.notify();
                }),
            )
            .child(content);
        scroll.style().restrict_scroll_to_axis = Some(true);
        div()
            .w_full()
            .h(px(viewport.height))
            .flex_shrink_0()
            .when(self.layout == Layout::Grid, |el| el.pr(px(GUTTER)))
            .child(scroll)
    }

    fn browser_item(&self, row_id: i64, body: Div, cx: &mut Context<Self>) -> Stateful<Div> {
        body.id(("browser-item", row_id as u64))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    window.focus(&this.focus);
                    if event.modifiers.control {
                        this.item_menu(row_id, window, cx);
                    } else if event.click_count == 2
                        && !event.modifiers.platform
                        && !event.modifiers.shift
                    {
                        this.open_item(row_id, cx);
                    } else {
                        this.select(row_id, event.modifiers.platform, event.modifiers.shift, cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    window.focus(&this.focus);
                    this.item_menu(row_id, window, cx);
                }),
            )
    }

    fn browser_card(&self, index: usize, dark: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let item = &self.rows[index];
        let id = item.row_id;
        let detail = self.browser.cache.get(id);
        let collection = self.header_colors.get(&id).copied();
        let expiry = detail
            .and_then(|row| row.deleted_at)
            .map(|date| self.expiry_badge(date));
        let category = self.browser_category(item);
        let card = Card {
            item,
            appearance: 1.,
            zone: self.browse.scope.zone(),
            size: self.browser.size,
            dark,
            chinese: self.chinese,
            selected: self.selected.contains(&id),
            hovered: self.browser.hovered == Some(id),
            media: detail.map(|row| &row.media),
            preview: detail.and_then(|row| row.text.as_deref()),
            highlight: self.browser.highlight.as_ref(),
            command_number: None,
            order: None,
        }
        .render_in_browser(
            category.as_deref().map(|name| {
                (
                    name,
                    symbol("tag", if dark { 0xa6a6aa } else { 0x76767a }, 10.),
                )
            }),
            collection,
            expiry,
        );
        self.browser_item(id, card, cx)
            .debug_selector(|| format!("card-{index}"))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.browser.hovered = Some(id);
                } else if this.browser.hovered == Some(id) {
                    this.browser.hovered = None;
                }
                cx.notify();
            }))
    }

    fn expiry_badge(&self, deleted: DateTime<Utc>) -> Div {
        let retention = self
            .preference_integer(PreferenceKey::RECENTLY_DELETED_DAYS, 30)
            .max(1);
        let days =
            (retention as f64 + (deleted - Utc::now()).num_seconds() as f64 / 86400.).ceil() as i64;
        let label = if days <= 0 {
            self.t("Expires soon")
        } else if self.chinese {
            self.t("^[%lld day](inflect: true) left")
                .replace("%lld", &days.to_string())
        } else if days == 1 {
            "1 day left".into()
        } else {
            format!("{days} days left")
        };
        div()
            .flex_shrink_0()
            .rounded_full()
            .px(px(7.))
            .text_size(px(10.5))
            .line_height(px(18.))
            .bg(rgba(0x8e8e931f))
            .when(days <= 3, |el| {
                el.bg(rgba(0xff950029)).text_color(rgb(0xff9500))
            })
            .child(label)
    }

    fn browser_category(&self, item: &ItemSummary) -> Option<String> {
        item.category
            .as_deref()
            .filter(|_| !item.is_sensitive)
            .map(|key| intelligence::category_name(key, self.chinese))
    }

    fn browser_source(&self, item: &ItemSummary) -> Option<String> {
        if item.is_sensitive {
            return None;
        }
        if item.source_app.as_deref() == Some(wdrop_domain::Item::OTHER_DEVICE_SOURCE) {
            Some(
                item.source_app_name
                    .clone()
                    .unwrap_or_else(|| self.t("Other Device").into()),
            )
        } else {
            item.source_app_name.clone()
        }
    }

    fn browser_date(&self, item: &ItemSummary, detail: Option<&loader::Detail>) -> String {
        let date = if self.section == Section::RecentlyDeleted {
            detail.and_then(|d| d.deleted_at)
        } else {
            parse_time(&item.created_at)
        };
        date.map(|d| {
            d.with_timezone(&Local)
                .format(if self.chinese {
                    "%Y/%-m/%-d %H:%M"
                } else {
                    "%-m/%-d/%y %-I:%M %p"
                })
                .to_string()
        })
        .unwrap_or_default()
    }
}

fn parse_time(value: &str) -> Option<DateTime<Utc>> {
    chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f")
        .ok()
        .map(|d| d.and_utc())
        .or_else(|| DateTime::parse_from_rfc3339(value).ok().map(|d| d.to_utc()))
        .or_else(|| DateTime::from_timestamp_millis((value.parse::<f64>().ok()? * 1000.) as i64))
}

pub(super) fn thumb_height(height: f32, content: f32) -> f32 {
    (height * height / content).max(28.).min(height)
}

impl ManagementWindow {
    fn browser_scrollbar(&self, viewport: &Viewport, dark: bool, cx: &mut Context<Self>) -> Div {
        let height = thumb_height(viewport.height, viewport.content);
        let top =
            (viewport.height - height) * viewport.offset / (viewport.content - viewport.height);
        let grab = px(height * 0.5);
        div()
            .absolute()
            .right_0()
            .bottom_0()
            .w(px(GUTTER))
            .h(px(viewport.height))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus);
                    this.browser.drag = Some(grab);
                    this.scroll_browser(event.position.y, grab, cx);
                }),
            )
            .child(
                div()
                    .id("browser-thumb")
                    .absolute()
                    .top(px(top + 3.))
                    .left(px(2.))
                    .w(px(11.))
                    .h(px((height - 6.).max(0.)))
                    .rounded_full()
                    .bg(rgba(if dark { 0xffffff8f } else { 0x00000066 }))
                    .feedback(rgba(if dark { 0xffffff55 } else { 0x00000044 }), 5.)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            window.focus(&this.focus);
                            this.browser.drag = Some(
                                event.position.y - this.browser.scroll.bounds().top() - px(top),
                            );
                            cx.notify();
                        }),
                    ),
            )
    }

    fn scroll_browser(&mut self, y: Pixels, grab: Pixels, cx: &mut Context<Self>) {
        let scroll = &self.browser.scroll;
        let bounds = scroll.bounds();
        let height = f32::from(bounds.size.height);
        let max = scroll.max_offset().height;
        let travel = height - thumb_height(height, height + f32::from(max));
        if travel > 0. {
            let progress = (f32::from(y - bounds.top() - grab) / travel).clamp(0., 1.);
            scroll.set_offset(point(px(0.), -max * progress));
            cx.notify();
        }
    }
}
