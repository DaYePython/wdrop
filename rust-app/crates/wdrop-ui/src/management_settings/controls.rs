use crate::motion::{self, Feedback};
use crate::{primary_text_color, secondary_text_color};
use gpui::{
    AnyElement, Div, ElementId, FontWeight, Rgba, Stateful, div, prelude::*, px, rgb, rgba,
};

pub(crate) fn accent(dark: bool) -> Rgba {
    if dark { rgb(0x409cff) } else { rgb(0x007aff) }
}

pub(super) fn accent_fill(dark: bool) -> Rgba {
    if dark {
        rgba(0x409cff24)
    } else {
        rgba(0x007aff1f)
    }
}

pub(crate) fn section(title: &str, rows: Vec<AnyElement>, dark: bool) -> AnyElement {
    group(title, rows, None, None, dark)
}

pub(crate) fn group(
    title: &str,
    rows: Vec<AnyElement>,
    accessory: Option<AnyElement>,
    footer: Option<AnyElement>,
    dark: bool,
) -> AnyElement {
    let border = if dark {
        rgba(0xffffff1a)
    } else {
        rgba(0x00000017)
    };
    let mut card = div()
        .w_full()
        .flex()
        .flex_col()
        .rounded(px(12.))
        .border(px(0.5))
        .border_color(border)
        .bg(if dark { rgb(0x2d2d2d) } else { rgb(0xffffff) })
        .shadow_sm()
        .px(px(12.));
    for (index, row) in rows.into_iter().enumerate() {
        card = card.child(
            div()
                .w_full()
                .min_h(px(22.))
                .py(px(9.))
                .flex()
                .flex_col()
                .justify_center()
                .when(index > 0, |item| item.border_t_1().border_color(border))
                .child(row),
        );
    }
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.))
        .when(!title.is_empty() || accessory.is_some(), |section| {
            section.child(
                div()
                    .min_h(px(18.))
                    .px(px(4.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(secondary_text_color(dark))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title.to_owned()),
                    )
                    .children(accessory),
            )
        })
        .child(card)
        .when_some(footer, |section, footer| {
            section.child(
                div()
                    .px(px(4.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(secondary_text_color(dark))
                    .child(footer),
            )
        })
        .into_any_element()
}

pub(crate) fn icon_row(
    icon: &'static str,
    title: &str,
    description: Option<&str>,
    control: impl IntoElement,
    dark: bool,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(super::icons::tile(icon, dark))
        .child(row(title, description, control, dark))
        .into_any_element()
}

pub(crate) fn disclosure_row(
    id: impl Into<ElementId>,
    title: impl Into<String>,
    expanded: bool,
    dark: bool,
) -> Stateful<Div> {
    let id = id.into();
    div()
        .debug_selector(|| id.to_string())
        .id(id)
        .w_full()
        .min_h(px(22.))
        .flex()
        .items_center()
        .gap(px(6.))
        .cursor_pointer()
        .child(
            div()
                .text_color(secondary_text_color(dark))
                .child(motion::chevron(expanded, 10., 90.)),
        )
        .child(title.into())
}

pub(crate) fn row(
    title: &str,
    description: Option<&str>,
    control: impl IntoElement,
    dark: bool,
) -> AnyElement {
    div()
        .flex()
        .flex_grow()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(13.))
                        .line_height(px(17.))
                        .child(title.to_owned()),
                )
                .when_some(description, |label, description| {
                    label.child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(secondary_text_color(dark))
                            .child(description.to_owned()),
                    )
                }),
        )
        .child(control)
        .into_any_element()
}

pub(crate) fn button(
    id: impl Into<ElementId>,
    title: impl Into<String>,
    dark: bool,
) -> Stateful<Div> {
    button_frame(id, dark).child(motion::Label(title.into()))
}

pub(crate) fn icon_button(
    id: impl Into<ElementId>,
    name: &'static str,
    dark: bool,
) -> Stateful<Div> {
    button_frame(id, dark).child(crate::tinted_symbol(name, primary_text_color(dark), 11.))
}

pub(crate) fn choice_button(
    id: impl Into<ElementId>,
    label: String,
    selected: bool,
    dark: bool,
) -> Stateful<Div> {
    button_frame(id, dark)
        .gap(px(4.))
        .when(selected, |el| {
            el.child(crate::tinted_symbol(
                "checkmark",
                primary_text_color(dark),
                10.,
            ))
        })
        .child(label)
}

pub(crate) fn checkbox(id: impl Into<ElementId>, checked: bool, dark: bool) -> Stateful<Div> {
    let id = id.into();
    div()
        .debug_selector(|| id.to_string())
        .id(id)
        .size(px(16.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .cursor_pointer()
        .active(|style| style.opacity(0.8))
        .child(motion::animate(
            "check",
            checked as u8 as f32,
            motion::SNAPPY,
            move |amount| {
                let border = rgba(if dark { 0xffffff4d } else { 0x00000040 });
                let mut fill = accent(dark);
                fill.a = amount.clamp(0., 1.);
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(motion::mix(border, accent(dark), amount))
                    .bg(fill)
                    .when(amount > 0., |control| {
                        let size = (10. - motion::distance(4. * (1. - amount))).round();
                        control.child(
                            crate::tinted_symbol("checkmark", rgb(0xffffff), size).opacity(fill.a),
                        )
                    })
            },
        ))
}

pub(crate) fn status_badge(
    title: impl Into<String>,
    icon: &'static str,
    color: Rgba,
    dark: bool,
) -> Div {
    let background = Rgba {
        r: color.r,
        g: color.g,
        b: color.b,
        a: color.a * 0.12,
    };
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .px(px(8.))
        .py(px(3.))
        .rounded_full()
        .bg(background)
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(primary_text_color(dark))
        .child(crate::tinted_symbol(icon, color, 12.))
        .child(title.into())
}

fn button_frame(id: impl Into<ElementId>, dark: bool) -> Stateful<Div> {
    let id = id.into();
    div()
        .debug_selector(|| id.to_string())
        .id(id)
        .min_h(px(23.))
        .flex_shrink_0()
        .px(px(9.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .border(px(0.5))
        .border_color(if dark {
            rgba(0xffffff17)
        } else {
            rgba(0x00000024)
        })
        .cursor_pointer()
        .bg(if dark { rgb(0x48484a) } else { rgb(0xfafafa) })
        .feedback(rgba(if dark { 0xffffff14 } else { 0x0000000d }), 6.)
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(primary_text_color(dark))
}

pub(crate) type BoundsTracker = std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>;

pub(crate) fn focusable(control: Stateful<Div>, dark: bool) -> Stateful<Div> {
    control
        .tab_index(0)
        .focus(move |el| el.border_1().border_color(accent(dark)))
}

pub(crate) fn track_bounds(control: Stateful<Div>) -> (Stateful<Div>, BoundsTracker) {
    let cell: BoundsTracker = Default::default();
    let recorded = cell.clone();
    let control = control.relative().child(
        gpui::canvas(
            |bounds, _, _| bounds,
            move |bounds, _, _, _| recorded.set(Some(bounds)),
        )
        .absolute()
        .inset_0(),
    );
    (control, cell)
}

pub(crate) fn picker_origin(
    tracked: &BoundsTracker,
    event: &gpui::ClickEvent,
    selected: Option<usize>,
) -> gpui::Point<gpui::Pixels> {
    match tracked.get() {
        Some(bounds) if selected.is_some() => gpui::point(bounds.left() - px(10.), bounds.top()),
        Some(bounds) => gpui::point(bounds.left(), bounds.bottom() + px(2.)),
        None => event.position(),
    }
}

pub(crate) fn switch(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    let id = id.into();
    div()
        .debug_selector(|| id.to_string())
        .id(id)
        .w(px(32.))
        .h(px(19.))
        .flex_shrink_0()
        .rounded_full()
        .cursor_pointer()
        .active(|track| track.opacity(0.8))
        .child(motion::animate(
            "switch",
            on as u8 as f32,
            motion::SNAPPY,
            move |amount| {
                div()
                    .size_full()
                    .relative()
                    .rounded_full()
                    .bg(motion::mix(rgba(0x85858980), rgb(0x007aff), amount))
                    .child(
                        div()
                            .absolute()
                            .top(px(2.))
                            .left(px(2. + 13. * amount))
                            .size(px(15.))
                            .rounded_full()
                            .bg(rgb(0xffffff))
                            .shadow_sm(),
                    )
            },
        ))
}

struct Help {
    text: String,
    dark: bool,
}

impl Render for Help {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .px(px(7.))
            .py(px(3.))
            .rounded(px(5.))
            .shadow_sm()
            .border_1()
            .border_color(crate::card_border_color(self.dark))
            .bg(if self.dark {
                rgb(0x3b3b3d)
            } else {
                rgb(0xfafafa)
            })
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(primary_text_color(self.dark))
            .child(self.text.clone())
    }
}

pub(crate) fn help(
    text: String,
    dark: bool,
) -> impl Fn(&mut gpui::Window, &mut gpui::App) -> gpui::AnyView {
    move |_, cx| {
        cx.new(|_| Help {
            text: text.clone(),
            dark,
        })
        .into()
    }
}
