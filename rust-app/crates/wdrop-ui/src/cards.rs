use super::card_media::CardMedia;
use super::{
    Platform, card_border_color, card_fill_color, card_header_color, localized,
    secondary_text_color, sheet_state::CardLayout, tinted_symbol,
};
use crate::motion;
use chrono::{DateTime, NaiveDateTime, Utc};
use gpui::{
    App, BoxShadow, Div, FontWeight, HighlightStyle, MouseButton, ObjectFit, Rgba, StyledImage,
    StyledText, Window, div, hsla, http_client::Url, img, point, prelude::*, px, rgb, rgba,
};
use std::borrow::Cow;
use wdrop_domain::{Item, SearchHighlight, SheetCardSize, StorageMode, Zone};
use wdrop_persistence::ItemSummary;

const RADIUS: f32 = 14.;
pub(super) const HEADER: f32 = 40.;
const FOOTER: f32 = 30.;

pub(super) fn is_masked(item: &ItemSummary, selected: bool, hovered: bool) -> bool {
    item.is_sensitive && !selected && !hovered
}

pub(super) struct Card<'a> {
    pub item: &'a ItemSummary,
    pub appearance: f32,
    pub zone: Zone,
    pub size: SheetCardSize,
    pub dark: bool,
    pub chinese: bool,
    pub selected: bool,
    pub hovered: bool,
    pub order: Option<usize>,
    pub command_number: Option<usize>,
    pub media: Option<&'a CardMedia>,
    pub highlight: Option<&'a SearchHighlight>,
    pub preview: Option<&'a str>,
}

impl Card<'_> {
    pub(super) fn render(self, collection: Option<Rgba>) -> Div {
        let category = self
            .item
            .category
            .as_deref()
            .filter(|_| !self.masked())
            .map(|key| crate::management::category_name(key, self.chinese));
        self.frame(
            self.header(collection, None),
            self.body(self.hovered),
            self.footer(
                category.as_deref(),
                category
                    .as_ref()
                    .map(|_| tinted_symbol("tag", secondary_text_color(self.dark), 10.)),
            ),
        )
    }

    pub(super) fn render_in_browser(
        self,
        category: Option<(&str, Div)>,
        collection: Option<Rgba>,
        expiry: Option<Div>,
    ) -> Div {
        // Selection and hover affect the frame. Only the inspector can reveal a sensitive item.
        let masked = self.item.is_sensitive;
        let content = Self {
            selected: false,
            hovered: false,
            media: self.media.filter(|_| !masked),
            ..self
        };
        let (header, footer) = if masked {
            (
                content.header(collection, None),
                div().h(px(FOOTER)).flex_shrink_0(),
            )
        } else {
            let (name, tag) = category.unzip();
            (self.header(collection, expiry), self.footer(name, tag))
        };
        // GPUI clips children to a rectangle even when the parent has corner radii.
        let header = header.rounded_tl(px(RADIUS)).rounded_tr(px(RADIUS));
        self.frame(header, content.body(self.hovered), footer)
    }

    fn frame(&self, header: Div, preview: Div, footer: Div) -> Div {
        let layout = CardLayout::from(self.size);
        div()
            .relative()
            .top(px(motion::distance(if self.selected { -2. } else { 0. })))
            .w(px(layout.width))
            .h(px(layout.height))
            .flex_shrink_0()
            .opacity(self.appearance.clamp(0., 1.))
            .child(CardSurface {
                appearance: self.appearance,
                selected: self.selected,
                hovered: self.hovered,
                order: self.order,
                stack: self.item.is_stack,
                dark: self.dark,
                layout,
                identity: self.item.id,
                header,
                preview,
                footer,
            })
    }
}

#[derive(IntoElement)]
struct CardSurface {
    appearance: f32,
    selected: bool,
    hovered: bool,
    order: Option<usize>,
    stack: bool,
    dark: bool,
    layout: CardLayout,
    identity: Option<uuid::Uuid>,
    header: Div,
    preview: Div,
    footer: Div,
}

impl RenderOnce for CardSurface {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let identity = self
            .identity
            .map(gpui::ElementId::from)
            .unwrap_or_else(|| "card-surface".into());
        window.with_element_namespace(identity, |window| self.surface(window, cx))
    }
}

impl CardSurface {
    fn surface(self, window: &mut Window, cx: &mut App) -> Div {
        let layout = self.layout;
        let selected = motion::value(
            window,
            cx,
            "selection",
            self.selected as u8 as f32,
            motion::SELECTION,
        );
        let hover = motion::value(
            window,
            cx,
            "hover",
            self.hovered as u8 as f32,
            motion::HOVER,
        );
        let badge = motion::presence(window, cx, "badge", self.order, motion::BADGE);
        let pressed = window.use_keyed_state("pressed", cx, |_, _| false);
        if *pressed.read(cx) && (!self.hovered || !window.is_window_active()) {
            pressed.update(cx, |state, _| *state = false);
        }
        let down = pressed.clone();
        let outside = pressed.clone();
        let press = motion::value(
            window,
            cx,
            "pressure",
            *pressed.read(cx) as u8 as f32,
            motion::PRESS,
        );
        let inset = motion::distance(0.0075 * press + 0.07 * (1. - self.appearance));
        let lift = motion::distance(2. * (self.selected as u8 as f32 - selected));
        let fill = card_fill_color(self.dark);
        let border = card_border_color(self.dark);
        let accent = rgb(if self.dark { 0x0a84ff } else { 0x007aff });
        let separator = || div().w_full().h(px(0.5)).flex_shrink_0().bg(border);
        let body = div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(RADIUS))
            .bg(fill)
            .child(self.header)
            .child(separator())
            .child(self.preview)
            .child(separator())
            .child(self.footer);
        let mut card = div()
            .absolute()
            .left(px(layout.width * inset))
            .right(px(layout.width * inset))
            .top(px(layout.height * inset + lift))
            .bottom(px(layout.height * inset - lift))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                down.update(cx, |state, cx| {
                    *state = true;
                    cx.notify();
                });
            })
            .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                if *pressed.read(cx) {
                    pressed.update(cx, |state, cx| {
                        *state = false;
                        cx.notify();
                    });
                }
            })
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                if *outside.read(cx) {
                    outside.update(cx, |state, cx| {
                        *state = false;
                        cx.notify();
                    });
                }
            })
            .rounded(px(RADIUS))
            .shadow(vec![BoxShadow {
                color: motion::mix(rgba(0x0000000f), rgba(0x0000001f), hover).into(),
                offset: point(px(0.), px(2. + 4. * hover)),
                blur_radius: px(5. + 7. * hover),
                spread_radius: px(0.),
            }]);
        if self.stack {
            for (shrink, rise, opacity) in [(0.1, 8., 0.75), (0.05, 4., 0.92)] {
                let inset = px(layout.width * shrink / 2.);
                let top = px(layout.height * shrink * 0.15 - rise);
                card = card.child(
                    div()
                        .absolute()
                        .left(inset)
                        .right(inset)
                        .top(top)
                        .h(px(HEADER))
                        .rounded(px(RADIUS))
                        .opacity(opacity)
                        .border(px(0.75))
                        .border_color(rgba(if self.dark { 0xffffff3d } else { 0x00000024 }))
                        .bg(rgb(if self.dark { 0x3a3a3e } else { 0xf5f5f5 })),
                );
            }
        }
        card.child(body)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(RADIUS))
                    .border(px(0.5))
                    .border_color(border),
            )
            .when(selected > 0., |card| {
                let expansion = motion::distance((1. - selected) * 0.025);
                card.child(
                    div()
                        .absolute()
                        .left(px(-3. - expansion * layout.width))
                        .right(px(-3. - expansion * layout.width))
                        .top(px(-3. - expansion * layout.height))
                        .bottom(px(-3. - expansion * layout.height))
                        .opacity(selected.clamp(0., 1.))
                        .rounded(px(RADIUS + 3.))
                        .border(px(2.5))
                        .border_color(accent),
                )
            })
            .when_some(badge, |card, (order, badge)| {
                let shrink = motion::distance(0.4 * (1. - badge));
                card.child(
                    div()
                        .debug_selector(|| format!("order-{order}"))
                        .absolute()
                        .top(px(-7. + 10. * shrink))
                        .left(px(-7. + 10. * shrink))
                        .opacity(badge)
                        .flex()
                        .items_center()
                        .justify_center()
                        .min_w(px(20. * (1. - shrink)))
                        .h(px(20. * (1. - shrink)))
                        .when(order >= 10, |badge| badge.px(px(4.)))
                        .bg(accent)
                        .rounded_full()
                        .border(px(1.5))
                        .border_color(fill)
                        .shadow_sm()
                        .text_size(px(11. * (1. - shrink)))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(0xffffff))
                        .child(motion::Label(order.to_string())),
                )
            })
    }
}

impl Card<'_> {
    fn masked(&self) -> bool {
        is_masked(self.item, self.selected, self.hovered)
    }

    fn label(&self, key: &'static str) -> &'static str {
        localized(key, self.chinese, false)
    }

    fn mark(&self, text: &str) -> StyledText {
        let styled = StyledText::new(text.to_owned());
        let Some(search) = self.highlight else {
            return styled;
        };
        let mark = HighlightStyle {
            color: Some(rgb(0x000000).into()),
            background_color: Some(rgb(0xffeb3b).into()),
            ..Default::default()
        };
        styled.with_highlights(search.ranges(text).into_iter().map(|range| (range, mark)))
    }

    fn multiline(&self, text: &str, lines: usize, height: f32) -> Div {
        // GPUI 0.2.2 can underflow its shared line-clamp budget on wrapped paragraphs.
        // Bound logical lines before shaping and clip any additional soft wraps.
        let end = text
            .match_indices('\n')
            .nth(lines - 1)
            .map_or(text.len(), |(end, _)| end);
        div()
            .w_full()
            .max_h(px(height * lines as f32))
            .line_height(px(height))
            .overflow_hidden()
            .child(self.mark(&text[..end]))
    }

    // Localized fallback labels and masked text aren't part of the search index.
    fn header_name(&self) -> (Cow<'_, str>, bool) {
        let item = self.item;
        if self.masked() {
            ("••••••••".into(), false)
        } else if item.is_renamed {
            (item.title.as_str().into(), true)
        } else if item.source_app.as_deref() == Some(Item::OTHER_DEVICE_SOURCE) {
            (
                item.source_app_name
                    .as_deref()
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| self.label("Other Device"))
                    .into(),
                false,
            )
        } else if let Some(name) = &item.source_app_name {
            let resolved = item
                .source_app
                .as_deref()
                .and_then(crate::platform::source_application_name);
            let raw_name = item
                .source_app
                .as_deref()
                .and_then(|source| source.rsplit(['\\', '/']).next().map(Self::executable_stem));
            let stored_name = Self::executable_stem(name);
            if let Some(resolved) = resolved {
                if raw_name.is_some_and(|raw| raw.eq_ignore_ascii_case(stored_name))
                    || Self::is_generic_source_name(stored_name)
                {
                    return (resolved.into(), false);
                }
            }
            (name.as_str().into(), true)
        } else if let Some(source) = &item.source_app
            && let Some(name) = crate::platform::source_application_name(source)
        {
            (name.into(), false)
        } else if self.zone != Zone::Library {
            (self.label("Unknown App").into(), false)
        } else if item.title.is_empty() {
            (
                localized(&format!("kind.single.{}", item.kind), self.chinese, true)
                    .to_owned()
                    .into(),
                false,
            )
        } else {
            (item.title.as_str().into(), true)
        }
    }

    fn is_generic_source_name(name: &str) -> bool {
        matches!(
            name.trim().to_ascii_lowercase().as_str(),
            "unknown" | "unknown app" | "未知" | "未知 app" | "application" | "app"
        )
    }

    fn executable_stem(name: &str) -> &str {
        let Some(start) = name.len().checked_sub(4) else {
            return name;
        };
        if name
            .get(start..)
            .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".exe"))
        {
            name.get(..start).unwrap_or(name)
        } else {
            name
        }
    }

    fn header(&self, collection: Option<Rgba>, expiry: Option<Div>) -> Div {
        let item = self.item;
        let (name, searchable) = self.header_name();
        let title = if searchable {
            self.mark(&name)
        } else {
            StyledText::new(name.into_owned())
        };
        let secondary = if collection.is_some() {
            rgba(0xffffffd9)
        } else {
            secondary_text_color(self.dark)
        };
        let source = self
            .media
            .filter(|_| self.zone != Zone::Library && !self.masked());
        let icon = source.and_then(|media| media.app_icon.clone());
        let (icon_size, icon_right, icon_top, icon_padding) = crate::platform::SOURCE_ICON;
        let tint = source.and_then(|media| media.tint).map(|mut color| {
            color.a *= if self.dark { 0.26 } else { 0.13 };
            color
        });
        div()
            .debug_selector(|| format!("card-header-{}", item.row_id))
            .flex()
            .items_center()
            .h(px(HEADER))
            .flex_shrink_0()
            .overflow_hidden()
            .bg(collection
                .or(tint)
                .unwrap_or_else(|| card_header_color(self.dark)))
            .when(collection.is_some(), |el| el.text_color(rgb(0xffffff)))
            .gap(px(5.))
            .pl(px(11.))
            .pr(px(if icon.is_some() { icon_padding } else { 11. }))
            .when_some(icon, |el, icon| {
                el.child(
                    img(icon)
                        .absolute()
                        .right(px(icon_right))
                        .top(px(icon_top))
                        .size(px(icon_size))
                        .object_fit(ObjectFit::Contain),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .line_height(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(10.5))
                            .line_height(px(13.))
                            .text_color(secondary)
                            .child(relative_time(&item.created_at, Utc::now(), self.chinese)),
                    ),
            )
            .when_some(self.command_number, |el, n| {
                let number = div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(if collection.is_some() {
                        0xffffff
                    } else if self.dark {
                        0x0a84ff
                    } else {
                        0x007aff
                    }))
                    .child(format!("⌘{n}"));
                el.child(motion::enter("shortcut-in", motion::HOVER, move |amount| {
                    number
                        .opacity(amount)
                        .relative()
                        .top(px(motion::distance(2. * (1. - amount))))
                }))
            })
            .when(item.is_sensitive, |el| {
                el.child(tinted_symbol("lock.fill", secondary, 11.))
            })
            .children(expiry)
            .when(item.is_file, |el| {
                el.child(match item.storage {
                    StorageMode::Moved => div()
                        .flex()
                        .items_center()
                        .h(px(16.))
                        .rounded(px(4.))
                        .px(px(4.))
                        .bg(rgba(if collection.is_some() {
                            0xffffff38
                        } else {
                            0xff95002e
                        }))
                        .child(super::symbol(
                            "scissors",
                            if collection.is_some() {
                                0xffffff
                            } else {
                                0xff9500
                            },
                            11.,
                        )),
                    StorageMode::Copy => tinted_symbol("doc.on.doc", secondary, 11.),
                    StorageMode::Reference => tinted_symbol("arrow.turn.up.right", secondary, 11.),
                })
            })
    }

    fn metadata(&self) -> String {
        if self.masked() {
            return String::new();
        }
        let item = self.item;
        if item.is_file {
            return item
                .byte_size
                .filter(|&bytes| bytes >= 0 && item.kind != "folder")
                .map(|bytes| file_size(bytes, self.chinese))
                .unwrap_or_default();
        }
        match item.kind.as_str() {
            "text" => localized(
                "%lld characters",
                self.chinese,
                item.text_character_count == 1,
            )
            .replace("%lld", &item.text_character_count.to_string()),
            "richText" => self.label("Rich Text").into(),
            "link" => self.label("Link").into(),
            "color" => "HEX".into(),
            "image" => self
                .media
                .and_then(|media| media.pixels)
                .map(|(w, h)| format!("{w} × {h}"))
                .unwrap_or_default(),
            _ => String::new(),
        }
    }

    fn footer(&self, category: Option<&str>, tag: Option<Div>) -> Div {
        let meta = self.metadata();
        div()
            .debug_selector(|| format!("card-footer-{}", self.item.row_id))
            .h(px(FOOTER))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.))
            .px(px(10.))
            .text_color(secondary_text_color(self.dark))
            .text_size(px(11.))
            .when_some(category, |el, name| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(18.))
                        .min_w_0()
                        .px(px(7.))
                        .rounded_full()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .bg(rgba(0x8e8e931f))
                        .when_some(tag, |el, tag| el.gap(px(6.)).child(tag))
                        .child(div().truncate().child(self.mark(name))),
                )
            })
            .when(!meta.is_empty(), |el| {
                el.child(div().ml_auto().truncate().child(meta))
            })
    }

    fn text_preview(&self) -> Cow<'_, str> {
        if let Some(loaded) = self.preview {
            return loaded.into();
        }
        let text = self.item.search_text.as_str();
        let Some(search) = self.highlight else {
            return text.into();
        };
        let excerpt = search.preview_for_card(text, self.size);
        if excerpt.as_ptr() == text.as_ptr() {
            excerpt.into()
        } else {
            format!("…{excerpt}").into()
        }
    }

    fn body(&self, hovered: bool) -> Div {
        let layout = CardLayout::from(self.size);
        let panel = div().flex().flex_col().flex_1().min_h_0().overflow_hidden();
        let secondary = secondary_text_color(self.dark);
        if self.masked() {
            return panel
                .debug_selector(|| format!("masked-{}", self.item.row_id))
                .items_center()
                .justify_center()
                .gap(px(8.))
                .text_color(secondary)
                .child(tinted_symbol("eye.slash", secondary, 28.))
                .child(
                    div()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .opacity(0.65)
                        .child("••••••••••••"),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .child(self.label("Sensitive content")),
                );
        }
        let image = self
            .media
            .and_then(|media| media.preview_image(hovered, false))
            .map(|image| {
                motion::enter("thumbnail", motion::FADE, move |progress| {
                    div().size_full().opacity(progress).child(image)
                })
            });
        if self.item.is_file {
            let side = match self.size {
                SheetCardSize::Small => 64.,
                SheetCardSize::Medium => 84.,
                SheetCardSize::Large => 108.,
            };
            return panel
                .items_center()
                .justify_center()
                .gap(px(10.))
                .px(px(12.))
                .child(
                    div()
                        .size(px(side))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(image.is_none(), |el| {
                            el.child(tinted_symbol("doc", secondary, 36.))
                        })
                        .when_some(image, |el, image| el.child(image))
                        .when_some(
                            self.media
                                .map(|media| media.file_count)
                                .filter(|&count| count > 1),
                            |el, count| {
                                el.child(
                                    div()
                                        .absolute()
                                        .right_0()
                                        .bottom_0()
                                        .px(px(6.))
                                        .min_w(px(20.))
                                        .h(px(20.))
                                        .rounded_full()
                                        .bg(rgba(0x000000b8))
                                        .text_color(rgb(0xffffff))
                                        .text_size(px(11.))
                                        .line_height(px(20.))
                                        .font_weight(FontWeight::BOLD)
                                        .text_center()
                                        .child(count.to_string()),
                                )
                            },
                        ),
                )
                .child(
                    self.multiline(&self.item.title, 2, 15.)
                        .text_center()
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM),
                );
        }
        match self.item.kind.as_str() {
            "link" => self.link(panel),
            "color" => {
                let hex = &self.item.search_text;
                let color = Rgba::try_from(hex.as_str()).unwrap_or(rgb(0));
                let light = 0.299 * color.r + 0.587 * color.g + 0.114 * color.b > 0.6;
                panel
                    .bg(color)
                    .justify_end()
                    .px(px(12.))
                    .py(px(10.))
                    .text_size(px(14.))
                    .font_family("Menlo")
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if light {
                        rgba(0x000000cc)
                    } else {
                        rgb(0xffffff)
                    })
                    .child(self.mark(hex))
            }
            "image" => panel
                .items_center()
                .justify_center()
                .when(image.is_none(), |el| {
                    el.child(tinted_symbol("photo", secondary, 32.))
                })
                .when_some(image, |el, image| {
                    el.child(div().absolute().inset_0().size_full().child(image))
                }),
            "richText"
                if self.highlight.is_none() && self.media.is_some_and(|m| m.rich.is_some()) =>
            {
                let rich = self.media.and_then(|m| m.rich.as_ref()).unwrap();
                panel
                    .px(px(10.))
                    .py(px(9.))
                    .text_size(px(12.5))
                    .line_height(px(19.))
                    .child(StyledText::new(rich.text.clone()).with_highlights(rich.styles.clone()))
            }
            _ => panel
                .debug_selector(|| format!("text-{}", self.item.row_id))
                .px(px(10.))
                .py(px(9.))
                .text_size(px(12.5))
                .child(self.multiline(&self.text_preview(), layout.lines, 19.)),
        }
    }

    fn link(&self, panel: Div) -> Div {
        let url = self.item.search_text.as_str();
        let parsed = Url::parse(url).ok();
        let host = parsed.as_ref().and_then(Url::host_str).unwrap_or(url);
        let host = host.strip_prefix("www.").unwrap_or(host);
        let address = url.split_once("://").map_or(url, |(_, address)| address);
        let has_title = !url.starts_with(&self.item.title);
        let title = if has_title { &self.item.title } else { address };
        let initial = host
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default();
        let hash = host
            .chars()
            .fold(0_u32, |hash, c| (hash * 31 + c as u32) & 0xffff);
        // Swift's site icon uses HSV saturation 0.55 and brightness 0.7.
        let background = hsla((hash % 360) as f32 / 360., 0.385 / 0.985, 0.5075, 1.);
        let secondary = secondary_text_color(self.dark);
        let icon = self.media.and_then(|media| media.thumbnail.clone());
        panel
            .p(px(12.))
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(26.))
                    .rounded(px(7.))
                    .overflow_hidden()
                    .when(icon.is_none(), |el| el.bg(background).child(initial))
                    .when_some(icon, |el, image| {
                        el.child(img(image).size_full().object_fit(ObjectFit::Contain))
                    })
                    .text_color(rgb(0xffffff))
                    .text_size(px(13.))
                    .font_weight(FontWeight::BOLD),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .overflow_hidden()
                    .gap(px(3.))
                    .child(
                        self.multiline(title, if has_title { 3 } else { 4 }, 16.)
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .when(has_title, |el| {
                        el.child(
                            div()
                                .text_size(px(11.))
                                .text_color(secondary)
                                .truncate()
                                .child(self.mark(address)),
                        )
                    }),
            )
            .child(
                div()
                    .mt_auto()
                    .text_size(px(11.))
                    .text_color(secondary)
                    .truncate()
                    .child(self.mark(host)),
            )
    }
}

fn relative_time(created_at: &str, now: DateTime<Utc>, chinese: bool) -> String {
    let created = NaiveDateTime::parse_from_str(created_at, "%Y-%m-%d %H:%M:%S%.f")
        .map(|date| date.and_utc())
        .or_else(|_| DateTime::parse_from_rfc3339(created_at).map(|date| date.to_utc()))
        .unwrap_or(now);
    Platform::relative_time(
        created.timestamp_millis() as f64 / 1000.,
        now.timestamp_millis() as f64 / 1000.,
        chinese,
    )
}

pub(super) fn file_size(bytes: i64, chinese: bool) -> String {
    if bytes == 0 {
        return if chinese { "0 kB" } else { "Zero kB" }.to_owned();
    }
    if bytes < 999 {
        return if chinese {
            format!("{bytes}字节")
        } else if bytes == 1 {
            "1 byte".into()
        } else {
            format!("{bytes} bytes")
        };
    }
    let mut value = bytes as f64;
    let mut formatted = String::new();
    for (unit, precision) in [("kB", 0), ("MB", 1), ("GB", 2), ("TB", 2), ("PB", 2)] {
        value /= 1000.;
        let scale = 10_f64.powi(precision);
        let rounded = (value * scale).round_ties_even() / scale;
        formatted = format!("{rounded} {unit}");
        if rounded < 1000. {
            break;
        }
    }
    formatted
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Render, TestAppContext, Window, size};

    fn note() -> ItemSummary {
        ItemSummary {
            row_id: 9,
            id: None,
            zone: wdrop_domain::Zone::Clipboard,
            title: "First line".into(),
            search_text: "First line\nSecond line".into(),
            text_character_count: 22,
            source_app_name: None,
            source_app: None,
            kind: "text".into(),
            category: None,
            is_stack: false,
            is_file: false,
            byte_size: None,
            is_preview_only: false,
            display_size: 22,
            storage: StorageMode::Copy,
            is_sensitive: false,
            is_renamed: false,
            created_at: "2026-12-12 15:58:58.518".into(),
            is_text_truncated: false,
        }
    }

    fn card(item: &ItemSummary) -> Card<'_> {
        Card {
            item,
            appearance: 1.,
            zone: Zone::Clipboard,
            size: SheetCardSize::Medium,
            dark: false,
            chinese: false,
            selected: false,
            hovered: false,
            order: None,
            command_number: None,
            media: None,
            highlight: None,
            preview: None,
        }
    }

    #[test]
    fn clipboard_header_without_a_source_uses_the_unknown_app_label() {
        let item = note();
        let mut content = card(&item);
        assert_eq!(content.header_name().0, "Unknown App");
        content.chinese = true;
        assert_eq!(content.header_name().0, "未知 App");
        content.zone = Zone::Library;
        assert_eq!(content.header_name().0, "First line");
    }

    #[test]
    fn remote_clipboard_items_show_the_paired_device_name() {
        let mut item = note();
        item.source_app = Some(Item::OTHER_DEVICE_SOURCE.into());
        item.source_app_name = Some("MacBook Pro".into());
        let mut content = card(&item);
        assert_eq!(content.header_name().0, "MacBook Pro");
        content.chinese = true;
        assert_eq!(content.header_name().0, "MacBook Pro");
        item.source_app_name = None;
        assert_eq!(card(&item).header_name().0, "Other Device");
        let mut content = card(&item);
        content.chinese = true;
        assert_eq!(content.header_name().0, "其他设备");
    }

    #[test]
    fn sensitive_card_reveals_title_and_metadata_on_hover_or_selection() {
        let mut item = note();
        item.is_sensitive = true;
        item.is_renamed = true;
        let mut content = card(&item);
        assert_eq!(content.header_name().0, "••••••••");
        assert!(content.metadata().is_empty());
        content.hovered = true;
        assert_eq!(content.header_name().0, "First line");
        assert_eq!(content.metadata(), "22 characters");
        content.hovered = false;
        content.selected = true;
        assert_eq!(content.header_name().0, "First line");
        assert_eq!(content.metadata(), "22 characters");
        content.selected = false;
        assert_eq!(content.header_name().0, "••••••••");
        assert!(content.metadata().is_empty());
    }

    #[test]
    fn clipboard_header_uses_source_name_unless_renamed() {
        let mut item = note();
        item.source_app_name = Some("Notes".into());
        assert_eq!(card(&item).header_name().0, "Notes");
        item.is_renamed = true;
        assert_eq!(card(&item).header_name().0, "First line");
    }

    #[test]
    fn multibyte_source_names_do_not_panic_when_stripping_exe() {
        let mut item = note();
        item.source_app = Some("com.tencent.xinWeChat".into());
        item.source_app_name = Some("微信".into());
        assert_eq!(card(&item).header_name().0, "微信");
    }

    #[test]
    fn localized_counts_and_relative_time_match_swift() {
        let mut item = note();
        item.text_character_count = 1;
        let mut content = card(&item);
        assert_eq!(content.metadata(), "1 character");
        content.chinese = true;
        assert_eq!(content.metadata(), "1 字");
        let now = "2026-12-12T15:59:20.518Z".parse().unwrap();
        assert_eq!(
            relative_time(&item.created_at, now, false),
            "22 seconds ago"
        );
        assert_eq!(
            relative_time("2026-12-12T23:58:58.518+08:00", now, true),
            "22秒钟前"
        );
        assert_eq!(file_size(171, false), "171 bytes");
        assert_eq!(file_size(171, true), "171字节");
        assert_eq!(file_size(22525, false), "23 kB");
        assert_eq!(file_size(1_234_567, false), "1.2 MB");
    }

    #[test]
    fn search_uses_the_matching_line_or_the_loaded_excerpt() {
        let mut item = note();
        item.search_text = format!("{}这是预算草案", "首段\n".repeat(9));
        let highlight = SearchHighlight::new("预算");
        let mut content = card(&item);
        content.highlight = highlight.as_ref();
        assert_eq!(content.text_preview(), "…这是预算草案");
        content.preview = Some("…全文末尾的预算");
        assert_eq!(content.text_preview(), "…全文末尾的预算");
    }

    #[gpui::test]
    fn sensitive_body_and_selection_badge_do_not_change_card_geometry(cx: &mut TestAppContext) {
        struct Row(ItemSummary, SheetCardSize, bool);
        impl Render for Row {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let mut content = card(&self.0);
                content.size = self.1;
                content.selected = self.2;
                content.order = self.2.then_some(12);
                div()
                    .flex()
                    .p(px(20.))
                    .child(content.render(None).debug_selector(|| "card".into()))
            }
        }
        let mut item = note();
        item.is_sensitive = true;
        item.search_text = "预算🙂".repeat(120) + "\n下一页";
        let (_, masked) =
            cx.add_window_view(|_, _| Row(item.clone(), SheetCardSize::Medium, false));
        assert!(masked.debug_bounds("masked-9").is_some());
        assert!(masked.debug_bounds("text-9").is_none());
        assert!(masked.debug_bounds("order-12").is_none());
        for (choice, width, height) in [
            (SheetCardSize::Small, 164., 188.),
            (SheetCardSize::Medium, 196., 224.),
            (SheetCardSize::Large, 236., 270.),
        ] {
            // GPUI 0.2.2 retains debug selectors across frames, so use a fresh window.
            let (_, cx) = cx.add_window_view(|_, _| Row(item.clone(), choice, true));
            assert!(cx.debug_bounds("masked-9").is_none());
            assert!(cx.debug_bounds("text-9").is_some());
            let bounds = cx.debug_bounds("card").unwrap();
            assert_eq!(bounds.size, size(px(width), px(height)));
            assert!(
                cx.debug_bounds("order-12")
                    .unwrap()
                    .contains(&bounds.origin)
            );
            assert_eq!(
                cx.debug_bounds("card-header-9").unwrap().size.height,
                px(40.)
            );
            let footer = cx.debug_bounds("card-footer-9").unwrap();
            assert_eq!(footer.size.height, px(30.));
            assert_eq!(footer.bottom(), bounds.bottom());
        }
    }
}
