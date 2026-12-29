use super::TextInput;
use gpui::{
    AnyElement, App, Entity, FontWeight, MouseButton, MouseDownEvent, Window, div, prelude::*, px,
    rgb, rgba,
};

pub(super) struct State {
    pub(super) input: Entity<TextInput>,
    focus_on_open: bool,
    focused: bool,
}

impl State {
    pub(super) fn new(input: Entity<TextInput>, focus_on_open: bool) -> Self {
        Self {
            input,
            focus_on_open,
            focused: false,
        }
    }

    pub(super) fn focus(&mut self, window: &mut Window, cx: &App) {
        if !self.focus_on_open {
            return;
        }
        let focus = self.input.read(cx).focus_handle();
        if !self.focused && !focus.is_focused(window) {
            window.focus(focus);
        }
        self.focused = focus.is_focused(window);
    }
}

pub(super) fn render<F, G>(
    state: &mut State,
    title: &str,
    subtitle: &str,
    confirm_title: &str,
    multiline: bool,
    secondary: Option<(&str, &str, Entity<TextInput>)>,
    dark: bool,
    window: &mut Window,
    cx: &App,
    cancel: F,
    confirm: G,
) -> AnyElement
where
    F: Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    G: Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
{
    state.focus(window, cx);
    let mut card = div()
        .w(px(420.))
        .max_w_full()
        .flex()
        .flex_col()
        .gap(px(10.))
        .rounded(px(12.))
        .border_1()
        .border_color(super::card_border_color(dark))
        .bg(if dark { rgb(0x303034) } else { rgb(0xffffff) })
        .p(px(18.))
        .shadow_lg()
        .child(
            div()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.to_owned()),
        );
    if !subtitle.is_empty() {
        card = card.child(
            div()
                .text_size(px(11.5))
                .text_color(super::secondary_text_color(dark))
                .child(subtitle.to_owned()),
        );
    }
    card = card.child(input_field(
        state.input.clone(),
        "prompt-name",
        multiline,
        dark,
        window,
        cx,
    ));
    if let Some((label, help, input)) = secondary {
        card = card
            .child(
                div()
                    .pt(px(4.))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .child(label.to_owned()),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(super::secondary_text_color(dark))
                    .child(help.to_owned()),
            )
            .child(input_field(
                input,
                "prompt-description",
                false,
                dark,
                window,
                cx,
            ));
    }
    let actions = div()
        .pt(px(4.))
        .flex()
        .justify_end()
        .gap(px(8.))
        .child(action_button("prompt-cancel", "Cancel", dark, cancel))
        .child(action_button(
            "prompt-confirm",
            confirm_title,
            dark,
            confirm,
        ));
    modal(card.child(actions))
}

fn input_field(
    input: Entity<TextInput>,
    selector: &'static str,
    multiline: bool,
    dark: bool,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let focused = input.read(cx).focus_handle().is_focused(window);
    super::motion::animate(
        ("modal-focus", input.entity_id()),
        focused as u8 as f32,
        super::motion::FADE,
        move |amount| {
            let field = div()
                .debug_selector(move || selector.to_owned())
                .w_full()
                .px(px(9.))
                .overflow_hidden()
                .rounded(px(7.))
                .border_1()
                .border_color(super::motion::mix(
                    super::card_border_color(dark),
                    rgb(0x0a84ff),
                    amount,
                ))
                .bg(rgb(if dark { 0x1e1e20 } else { 0xf7f7f9 }));
            let field = if multiline {
                field.h(px(200.)).py(px(6.))
            } else {
                field.h(px(30.)).flex().items_center()
            };
            field.child(input)
        },
    )
    .into_any_element()
}

fn action_button<F>(id: &'static str, title: &str, dark: bool, click: F) -> gpui::Div
where
    F: Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
{
    div()
        .debug_selector(move || id.to_owned())
        .h(px(28.))
        .px(px(12.))
        .flex()
        .items_center()
        .rounded(px(7.))
        .cursor_pointer()
        .bg(rgb(if dark { 0x454549 } else { 0xe9e9ec }))
        .text_size(px(12.))
        .child(title.to_owned())
        .on_mouse_down(MouseButton::Left, click)
}

fn modal(card: gpui::Div) -> AnyElement {
    super::motion::enter("text-prompt", super::motion::BADGE, move |amount| {
        let scale = 1. - super::motion::distance(0.03 * (1. - amount));
        div()
            .debug_selector(|| "text-prompt-modal".to_owned())
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000088))
            .opacity(amount.clamp(0., 1.))
            .child(card.w(px(420. * scale)).p(px(18. * scale)))
    })
    .into_any_element()
}
