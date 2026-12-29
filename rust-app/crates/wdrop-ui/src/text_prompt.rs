use super::{
    TextInput, card_border_color, card_fill_color, motion, primary_text_color, secondary_text_color,
};
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, FontWeight, KeyDownEvent,
    MouseButton, Subscription, WeakFocusHandle, Window, div, prelude::*, px, rgb, rgba,
};

pub(crate) struct Form {
    pub(crate) title: String,
    pub(crate) message: String,
    pub(crate) primary: Field,
    pub(crate) secondary: Option<Field>,
    pub(crate) confirm: String,
}

pub(crate) struct Field {
    pub(crate) label: String,
    pub(crate) hint: String,
    pub(crate) initial: String,
    pub(crate) kind: FieldKind,
    pub(crate) required: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum FieldKind {
    Text,
    Editor,
    Secure,
}

impl Field {
    pub(crate) fn text(label: impl Into<String>, initial: String) -> Self {
        Self {
            label: label.into(),
            hint: String::new(),
            initial,
            kind: FieldKind::Text,
            required: true,
        }
    }
}

struct InputField {
    label: String,
    hint: String,
    kind: FieldKind,
    required: bool,
    input: Entity<TextInput>,
    _observe: Subscription,
}

impl InputField {
    fn new<V: 'static>(
        field: Field,
        select_initial: bool,
        parent_focus: FocusHandle,
        cx: &mut Context<V>,
    ) -> Self {
        let masked = matches!(field.kind, FieldKind::Secure);
        let input = cx.new(|cx| {
            let input = TextInput::with_placeholder(cx, "".into(), masked)
                .with_ime_focus_parent(parent_focus);
            let mut input = if matches!(field.kind, FieldKind::Editor) {
                input.with_multiline()
            } else {
                input
            };
            input.set_text(&field.initial, cx);
            if select_initial {
                input.select_all_text(cx);
            }
            input
        });
        let observe = cx.observe(&input, |_, _, cx| cx.notify());
        Self {
            label: field.label,
            hint: field.hint,
            kind: field.kind,
            required: field.required,
            input,
            _observe: observe,
        }
    }

    fn valid(&self, cx: &App) -> bool {
        let input = self.input.read(cx);
        let text = input.text();
        !input.is_composing()
            && (!self.required
                || if matches!(self.kind, FieldKind::Secure) {
                    !text.is_empty()
                } else {
                    !text.trim().is_empty()
                })
    }

    fn focus<'a>(&self, cx: &'a App) -> &'a FocusHandle {
        self.input.read(cx).focus_handle()
    }

    fn finish(self, accepted: bool, cx: &mut App) -> Option<String> {
        self.input.update(cx, |input, cx| {
            let value = accepted.then(|| input.text().to_owned());
            input.clear_if_masked(cx);
            value
        })
    }
}

pub(super) enum KeyAction {
    Focus(FocusHandle),
    Cancel,
    Confirm,
    Block,
}

pub(super) struct State {
    title: String,
    message: String,
    primary: InputField,
    secondary: Option<InputField>,
    cancel: String,
    confirm: String,
    cancel_focus: FocusHandle,
    confirm_focus: FocusHandle,
    focus_on_open: bool,
    previous_focus: Option<WeakFocusHandle>,
}

impl State {
    pub(super) fn new<V: 'static>(
        form: Form,
        cancel: impl Into<String>,
        parent_focus: FocusHandle,
        cx: &mut Context<V>,
    ) -> Self {
        let secondary_focus = parent_focus.clone();
        Self {
            title: form.title,
            message: form.message,
            primary: InputField::new(form.primary, true, parent_focus, cx),
            secondary: form
                .secondary
                .map(|field| InputField::new(field, false, secondary_focus, cx)),
            cancel: cancel.into(),
            confirm: form.confirm,
            cancel_focus: cx.focus_handle(),
            confirm_focus: cx.focus_handle(),
            focus_on_open: true,
            previous_focus: None,
        }
    }

    pub(super) fn can_confirm(&self, cx: &App) -> bool {
        self.primary.valid(cx) && self.secondary.as_ref().is_none_or(|field| field.valid(cx))
    }

    pub(super) fn restore_focus(&self, window: &mut Window, fallback: &FocusHandle) {
        if let Some(previous) = self
            .previous_focus
            .as_ref()
            .and_then(WeakFocusHandle::upgrade)
        {
            window.focus(&previous);
        } else {
            window.focus(fallback);
        }
    }

    pub(super) fn finish(self, accepted: bool, cx: &mut App) -> (Option<String>, Option<String>) {
        (
            self.primary.finish(accepted, cx),
            self.secondary.and_then(|field| field.finish(accepted, cx)),
        )
    }

    #[cfg(test)]
    pub(super) fn primary_input(&self) -> &Entity<TextInput> {
        &self.primary.input
    }

    #[cfg(test)]
    pub(super) fn secondary_input(&self) -> Option<&Entity<TextInput>> {
        self.secondary.as_ref().map(|field| &field.input)
    }

    #[cfg(test)]
    pub(super) fn message(&self) -> &str {
        &self.message
    }

    pub(super) fn key_action(
        &self,
        event: &KeyDownEvent,
        window: &Window,
        cx: &App,
    ) -> Option<KeyAction> {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let fields = std::iter::once(&self.primary).chain(self.secondary.iter());
        if fields
            .clone()
            .any(|field| field.input.read(cx).is_composing())
        {
            return None;
        }
        match key {
            "escape" => Some(KeyAction::Cancel),
            "tab"
                if !modifiers.control
                    && !modifiers.platform
                    && !modifiers.alt
                    && !modifiers.function =>
            {
                let ready = self.can_confirm(cx);
                let stops = fields
                    .map(|field| field.focus(cx))
                    .chain(std::iter::once(&self.cancel_focus))
                    .chain(ready.then_some(&self.confirm_focus))
                    .collect::<Vec<_>>();
                let current = stops.iter().position(|focus| focus.is_focused(window));
                let next = match (current, modifiers.shift) {
                    (Some(0) | None, true) => stops.len() - 1,
                    (Some(index), true) => index - 1,
                    (Some(index), false) => (index + 1) % stops.len(),
                    (None, false) => 0,
                };
                Some(KeyAction::Focus(stops[next].clone()))
            }
            "enter" | "return" => {
                let editing_multiline = fields.into_iter().any(|field| {
                    matches!(field.kind, FieldKind::Editor) && field.focus(cx).is_focused(window)
                });
                if editing_multiline && !modifiers.secondary() {
                    return None;
                }
                Some(self.button_action(window, cx))
            }
            "space"
                if self.cancel_focus.is_focused(window)
                    || self.confirm_focus.is_focused(window) =>
            {
                Some(self.button_action(window, cx))
            }
            _ => None,
        }
    }

    fn button_action(&self, window: &Window, cx: &App) -> KeyAction {
        if self.cancel_focus.is_focused(window) {
            KeyAction::Cancel
        } else if self.can_confirm(cx) {
            KeyAction::Confirm
        } else {
            KeyAction::Block
        }
    }

    pub(super) fn render(
        &mut self,
        dark: bool,
        window: &mut Window,
        cx: &App,
        cancel: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        confirm: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        if std::mem::take(&mut self.focus_on_open) {
            self.previous_focus = window.focused(cx).map(|focus| focus.downgrade());
            window.focus(self.primary.focus(cx));
        }
        let can_confirm = self.can_confirm(cx);
        let accent = rgb(if dark { 0x459bff } else { 0x0066db });
        let palette = Palette { dark, accent };
        let width = if matches!(self.primary.kind, FieldKind::Editor) {
            480.
        } else if self.secondary.is_some() || !self.message.is_empty() {
            400.
        } else {
            340.
        };
        let heading = div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(
                div()
                    .text_size(px(17.))
                    .line_height(px(22.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.title.clone()),
            )
            .when(!self.message.is_empty(), |heading| {
                heading.child(
                    div()
                        .text_color(secondary_text_color(dark))
                        .child(self.message.clone()),
                )
            });
        let fields = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                self.primary
                    .render("prompt-name", palette, true, window, cx),
            )
            .children(
                self.secondary
                    .iter()
                    .map(|field| field.render("prompt-description", palette, false, window, cx)),
            );
        let actions = div()
            .flex()
            .justify_end()
            .flex_wrap()
            .gap(px(8.))
            .child(
                palette
                    .button(
                        "prompt-cancel",
                        &self.cancel,
                        Some(&self.cancel_focus),
                        false,
                        window,
                    )
                    .on_click(cancel),
            )
            .child(
                palette
                    .button(
                        "prompt-confirm",
                        &self.confirm,
                        can_confirm.then_some(&self.confirm_focus),
                        true,
                        window,
                    )
                    .when(can_confirm, |button| button.on_click(confirm)),
            );
        let card = div()
            .id("text-prompt-card")
            .w(px(width))
            .max_w_full()
            .max_h_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(16.))
            .p(px(20.))
            .rounded(px(22.))
            .border_1()
            .border_color(card_border_color(dark))
            .bg(card_fill_color(dark))
            .shadow_lg()
            .text_size(px(13.))
            .line_height(px(18.))
            .text_color(primary_text_color(dark))
            .child(heading.flex_shrink_0())
            .child(fields.flex_shrink_0())
            .child(actions.flex_shrink_0());

        motion::enter("text-prompt", motion::FADE, move |amount| {
            div()
                .debug_selector(|| "text-prompt-modal".to_owned())
                .occlude()
                .absolute()
                .inset_0()
                .p(px(12.))
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(if dark { 0x00000070 } else { 0x15171e45 }))
                .opacity(amount.clamp(0., 1.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(card)
        })
        .into_any_element()
    }
}

#[derive(Clone, Copy)]
struct Palette {
    dark: bool,
    accent: gpui::Rgba,
}

impl InputField {
    fn render(
        &self,
        selector: &'static str,
        palette: Palette,
        primary: bool,
        window: &Window,
        cx: &App,
    ) -> gpui::Div {
        let height = match self.kind {
            FieldKind::Editor if primary => 240.,
            FieldKind::Editor => 72.,
            _ => 32.,
        };
        let focused = self.focus(cx).is_focused(window);
        let dark = palette.dark;
        div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.label.clone()),
            )
            .child(
                div()
                    .debug_selector(move || selector.to_owned())
                    .w_full()
                    .h(px(height))
                    .px(px(9.))
                    .py(px(6.))
                    .flex()
                    .overflow_hidden()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if focused {
                        palette.accent
                    } else {
                        card_border_color(dark)
                    })
                    .bg(rgb(if dark { 0x222224 } else { 0xf8f8fa }))
                    .child(self.input.clone()),
            )
            .when(!self.hint.is_empty(), |row| {
                row.child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(secondary_text_color(dark))
                        .child(self.hint.clone()),
                )
            })
    }
}

impl Palette {
    fn button(
        self,
        id: &'static str,
        title: &str,
        focus: Option<&FocusHandle>,
        primary: bool,
        window: &Window,
    ) -> gpui::Stateful<gpui::Div> {
        let dark = self.dark;
        let (background, hover, pressed, text) = match (primary, focus.is_some(), dark) {
            (true, true, true) => (0x2877d6, 0x2d7edc, 0x216bc2, rgb(0xffffff)),
            (true, true, false) => (0x0066db, 0x0060ce, 0x0056b8, rgb(0xffffff)),
            (true, false, true) => (0x393a3e, 0x393a3e, 0x393a3e, secondary_text_color(dark)),
            (true, false, false) => (0xeaebee, 0xeaebee, 0xeaebee, secondary_text_color(dark)),
            (false, _, true) => (0x454549, 0x505055, 0x3c3c40, primary_text_color(dark)),
            (false, _, false) => (0xefeff1, 0xe7e7eb, 0xdedee3, primary_text_color(dark)),
        };
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .h(px(32.))
            .min_w(px(76.))
            .px(px(12.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .border_1()
            .border_color(if focus.is_some_and(|focus| focus.is_focused(window)) {
                self.accent
            } else {
                rgba(0)
            })
            .bg(rgb(background))
            .text_color(text)
            .font_weight(FontWeight::MEDIUM)
            .when_some(focus, |button, focus| {
                button
                    .track_focus(focus)
                    .cursor_pointer()
                    .hover(move |style| style.bg(rgb(hover)))
                    .active(move |style| style.bg(rgb(pressed)))
            })
            .child(title.to_owned())
    }
}
