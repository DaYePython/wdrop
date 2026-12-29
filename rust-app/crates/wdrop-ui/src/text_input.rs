use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, KeyBinding,
    KeyDownEvent, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad,
    Pixels, Point, Render, ScrollWheelEvent, SharedString, Style, TextAlign, TextRun,
    UTF16Selection, UnderlineStyle, Window, WrappedLine, actions, div, fill, hsla, point,
    prelude::*, px, relative, rgba,
};
#[cfg(any(target_os = "macos", test))]
use gpui::{Menu, MenuItem, OsAction, SystemMenuType};
use unicode_segmentation::UnicodeSegmentation;

actions!(
    text_input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        SelectHome,
        SelectEnd,
        DeleteToStart,
        Undo,
        Redo,
        SelectAll,
        Home,
        End,
        Paste,
        Copy,
        Cut
    ]
);

actions!(wdrop_app, [Quit]);

const KEY_CONTEXT: &str = "WdropSearchInput";

#[derive(Clone)]
struct Edit {
    content: SharedString,
    selection: Range<usize>,
    reversed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TextChanged {
    pub text: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TextNavigation {
    pub delta: i32,
    pub extend: bool,
}

pub struct TextInput {
    focus: FocusHandle,
    ime_focus_parent: Option<FocusHandle>,
    content: SharedString,
    placeholder: SharedString,
    scroll_x: Pixels,
    scroll_y: Pixels,
    follow_caret: bool,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_lines: Vec<WrappedLine>,
    last_line_height: Pixels,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
    masked: bool,
    multiline: bool,
    navigation_events: bool,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
}

const MASK_CHARACTER: char = '•';

impl TextInput {
    pub fn new(cx: &mut Context<Self>, placeholder: &'static str) -> Self {
        Self::with_placeholder(cx, placeholder.into(), false)
    }

    pub fn with_placeholder(
        cx: &mut Context<Self>,
        placeholder: SharedString,
        masked: bool,
    ) -> Self {
        Self {
            focus: cx.focus_handle(),
            ime_focus_parent: None,
            content: SharedString::default(),
            placeholder,
            scroll_x: px(0.),
            scroll_y: px(0.),
            follow_caret: true,
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_lines: Vec::new(),
            last_line_height: px(0.),
            last_bounds: None,
            is_selecting: false,
            masked,
            multiline: false,
            navigation_events: false,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn with_multiline(mut self) -> Self {
        self.multiline = true;
        self
    }

    pub fn with_navigation_events(mut self) -> Self {
        self.navigation_events = true;
        self
    }

    pub fn with_tab_stop(mut self) -> Self {
        self.focus = self.focus.tab_stop(true);
        self
    }

    pub fn with_ime_focus_parent(mut self, parent: FocusHandle) -> Self {
        self.ime_focus_parent = Some(parent);
        self
    }

    pub fn text(&self) -> &str {
        self.content.as_ref()
    }

    pub fn is_multiline(&self) -> bool {
        self.multiline
    }

    #[cfg(test)]
    pub(crate) fn painted_bounds(&self) -> Option<Bounds<Pixels>> {
        self.last_bounds
    }

    pub(crate) fn clear_if_masked(&mut self, cx: &mut Context<Self>) {
        if self.masked {
            self.set_text("", cx);
        }
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.follow_caret = true;
        self.undo.clear();
        self.redo.clear();
        self.marked_range = None;
        self.is_selecting = false;
        if self.text() == text {
            cx.notify();
            return;
        }
        let end = text.len();
        self.content = text.to_owned().into();
        self.selected_range = end..end;
        self.selection_reversed = false;
        self.emit_changed(cx);
    }

    pub fn select_all_text(&mut self, cx: &mut Context<Self>) {
        self.follow_caret = true;
        self.selected_range = 0..self.text().len();
        self.selection_reversed = false;
        cx.notify();
    }

    pub fn element(entity: Entity<Self>) -> TextInputElement {
        TextInputElement { input: entity }
    }

    pub fn bind_keys(cx: &mut App) {
        cx.bind_keys([
            KeyBinding::new("backspace", Backspace, Some(KEY_CONTEXT)),
            KeyBinding::new("delete", Delete, Some(KEY_CONTEXT)),
            KeyBinding::new("left", Left, Some(KEY_CONTEXT)),
            KeyBinding::new("right", Right, Some(KEY_CONTEXT)),
            KeyBinding::new("shift-left", SelectLeft, Some(KEY_CONTEXT)),
            KeyBinding::new("shift-right", SelectRight, Some(KEY_CONTEXT)),
            KeyBinding::new("cmd-shift-left", SelectHome, Some(KEY_CONTEXT)),
            KeyBinding::new("cmd-shift-right", SelectEnd, Some(KEY_CONTEXT)),
            KeyBinding::new("cmd-backspace", DeleteToStart, Some(KEY_CONTEXT)),
            KeyBinding::new("cmd-z", Undo, Some(KEY_CONTEXT)),
            KeyBinding::new("cmd-shift-z", Redo, Some(KEY_CONTEXT)),
            KeyBinding::new("cmd-a", SelectAll, Some(KEY_CONTEXT)),
            KeyBinding::new("home", Home, Some(KEY_CONTEXT)),
            KeyBinding::new("end", End, Some(KEY_CONTEXT)),
            KeyBinding::new("cmd-v", Paste, Some(KEY_CONTEXT)),
            KeyBinding::new("cmd-c", Copy, Some(KEY_CONTEXT)),
            KeyBinding::new("cmd-x", Cut, Some(KEY_CONTEXT)),
            KeyBinding::new("cmd-q", Quit, None),
        ]);
        #[cfg(not(target_os = "macos"))]
        cx.bind_keys([
            KeyBinding::new("ctrl-a", SelectAll, Some(KEY_CONTEXT)),
            KeyBinding::new("ctrl-v", Paste, Some(KEY_CONTEXT)),
            KeyBinding::new("ctrl-c", Copy, Some(KEY_CONTEXT)),
            KeyBinding::new("ctrl-x", Cut, Some(KEY_CONTEXT)),
            KeyBinding::new("ctrl-z", Undo, Some(KEY_CONTEXT)),
            KeyBinding::new("ctrl-shift-z", Redo, Some(KEY_CONTEXT)),
            KeyBinding::new("ctrl-y", Redo, Some(KEY_CONTEXT)),
        ]);
        cx.on_action(|_: &Quit, cx: &mut App| cx.quit());
        #[cfg(target_os = "macos")]
        cx.set_menus(application_menus(
            crate::Platform::prefers_simplified_chinese(),
        ));
    }

    fn emit_changed(&self, cx: &mut Context<Self>) {
        cx.emit(TextChanged {
            text: self.text().to_owned(),
        });
        cx.notify();
    }

    fn snapshot(&self) -> Edit {
        Edit {
            content: self.content.clone(),
            selection: self.selected_range.clone(),
            reversed: self.selection_reversed,
        }
    }

    fn restore(&mut self, edit: Edit, cx: &mut Context<Self>) {
        self.follow_caret = true;
        self.content = edit.content;
        self.selected_range = edit.selection;
        self.selection_reversed = edit.reversed;
        self.marked_range = None;
        self.emit_changed(cx);
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(previous) = self.undo.pop() {
            self.redo.push(self.snapshot());
            self.restore(previous, cx);
        }
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(next) = self.redo.pop() {
            self.undo.push(self.snapshot());
            self.restore(next, cx);
        }
    }

    fn delete_to_start(&mut self, _: &DeleteToStart, window: &mut Window, cx: &mut Context<Self>) {
        let mut range = self.selected_range.clone();
        if range.is_empty() {
            range.start = if self.multiline {
                self.line_start(range.end)
            } else {
                0
            };
        }
        self.replace_text_in_range(Some(range_to_utf16(self.text(), &range)), "", window, cx);
    }

    fn begin_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            window.focus(&self.focus);
            self.select_all_text(cx);
        }
    }

    fn replace_range(&mut self, range: Range<usize>, text: &str) {
        self.follow_caret = true;
        let start = clamp_char_boundary(self.text(), range.start);
        let end = clamp_char_boundary(self.text(), range.end);
        if self.marked_range.is_none() && &self.text()[start..end] != text {
            if self.undo.len() >= 100 {
                self.undo.remove(0);
            }
            self.undo.push(self.snapshot());
            self.redo.clear();
        }
        let content = format!("{}{}{}", &self.text()[..start], text, &self.text()[end..]);
        self.content = content.into();
        let cursor = start + text.len();
        self.selected_range = cursor..cursor;
        self.selection_reversed = false;
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.follow_caret = true;
        let offset = clamp_char_boundary(self.text(), offset);
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.follow_caret = true;
        let offset = clamp_char_boundary(self.text(), offset);
        let anchor = if self.selection_reversed {
            self.selected_range.end
        } else {
            self.selected_range.start
        };
        if offset < anchor {
            self.selected_range = offset..anchor;
            self.selection_reversed = true;
        } else {
            self.selected_range = anchor..offset;
            self.selection_reversed = false;
        }
        cx.notify();
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        if self.navigation_events {
            cx.emit(TextNavigation {
                delta: -1,
                extend: false,
            });
            return;
        }
        let offset = if self.selected_range.is_empty() {
            previous_boundary(self.text(), self.cursor_offset())
        } else {
            self.selected_range.start
        };
        self.move_to(offset, cx);
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        if self.navigation_events {
            cx.emit(TextNavigation {
                delta: 1,
                extend: false,
            });
            return;
        }
        let offset = if self.selected_range.is_empty() {
            next_boundary(self.text(), self.cursor_offset())
        } else {
            self.selected_range.end
        };
        self.move_to(offset, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        if self.navigation_events {
            cx.emit(TextNavigation {
                delta: -1,
                extend: true,
            });
            return;
        }
        let offset = previous_boundary(self.text(), self.cursor_offset());
        self.select_to(offset, cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        if self.navigation_events {
            cx.emit(TextNavigation {
                delta: 1,
                extend: true,
            });
            return;
        }
        let offset = next_boundary(self.text(), self.cursor_offset());
        self.select_to(offset, cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.select_all_text(cx);
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        let offset = if self.multiline {
            self.line_start(self.cursor_offset())
        } else {
            0
        };
        self.move_to(offset, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        let offset = if self.multiline {
            self.line_end(self.cursor_offset())
        } else {
            self.text().len()
        };
        self.move_to(offset, cx);
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let text = if self.multiline {
                text
            } else {
                text.replace(['\n', '\r'], " ")
            };
            self.replace_text_in_range(None, &text, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if self.masked {
            return;
        }
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.text()[self.selected_range.clone()].to_owned(),
            ));
        } else {
            cx.propagate();
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if self.masked {
            return;
        }
        self.copy(&Copy, window, cx);
        if !self.selected_range.is_empty() {
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    pub fn has_selection(&self) -> bool {
        !self.selected_range.is_empty()
    }

    pub fn is_composing(&self) -> bool {
        self.marked_range.is_some()
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        let mut range = self.selected_range.clone();
        if range.is_empty() {
            range.start = previous_boundary(self.text(), range.end);
        }
        self.replace_text_in_range(Some(range_to_utf16(self.text(), &range)), "", window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        let mut range = self.selected_range.clone();
        if range.is_empty() {
            range.end = next_boundary(self.text(), range.start);
        }
        self.replace_text_in_range(Some(range_to_utf16(self.text(), &range)), "", window, cx);
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus);
        cx.stop_propagation();
        self.is_selecting = true;
        let offset = self.index_for_mouse_position(event.position);
        if event.modifiers.shift {
            self.select_to(offset, cx);
        } else {
            self.move_to(offset, cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), cx);
        }
    }

    fn on_scroll_wheel(
        &mut self,
        event: &ScrollWheelEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bounds) = self.last_bounds.filter(|_| self.multiline) else {
            return;
        };
        let max_scroll = (total_height(&self.last_lines, self.last_line_height)
            - bounds.size.height)
            .max(px(0.));
        let delta = event.delta.pixel_delta(self.last_line_height).y;
        let next = (self.scroll_y - delta).clamp(px(0.), max_scroll);
        if next != self.scroll_y {
            self.scroll_y = next;
            self.follow_caret = false;
            cx.notify();
            cx.stop_propagation();
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.multiline || self.is_composing() {
            return;
        }
        let mods = event.keystroke.modifiers;
        if mods.platform || mods.control || mods.alt || mods.function {
            return;
        }
        match event.keystroke.key.as_str() {
            "up" | "down" => {
                let delta = if event.keystroke.key == "up" { -1 } else { 1 };
                if let Some(offset) = self.vertical_offset(delta) {
                    if mods.shift {
                        self.select_to(offset, cx);
                    } else {
                        self.move_to(offset, cx);
                    }
                    cx.stop_propagation();
                }
            }
            "enter" | "return" => {
                self.replace_text_in_range(None, "\n", window, cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn display_offset(&self, offset: usize) -> usize {
        if self.masked {
            self.text()[..clamp_char_boundary(self.text(), offset)]
                .chars()
                .count()
                * MASK_CHARACTER.len_utf8()
        } else {
            offset
        }
    }

    fn content_offset(&self, offset: usize) -> usize {
        if self.masked {
            self.text()
                .char_indices()
                .nth(offset / MASK_CHARACTER.len_utf8())
                .map_or(self.text().len(), |(index, _)| index)
        } else {
            clamp_char_boundary(self.text(), offset)
        }
    }

    fn line_start(&self, offset: usize) -> usize {
        self.text()[..clamp_char_boundary(self.text(), offset)]
            .rfind('\n')
            .map_or(0, |index| index + 1)
    }

    fn line_end(&self, offset: usize) -> usize {
        let offset = clamp_char_boundary(self.text(), offset);
        self.text()[offset..]
            .find('\n')
            .map_or(self.text().len(), |index| offset + index)
    }

    fn vertical_offset(&self, delta: i32) -> Option<usize> {
        let line_height = self.last_line_height;
        if line_height <= px(0.) || self.last_lines.is_empty() {
            return None;
        }
        let cursor = self.display_offset(self.cursor_offset());
        let (line_index, local) = locate_offset(&self.last_lines, cursor);
        let line = self.last_lines.get(line_index)?;
        let cursor_point = line.position_for_index(local, line_height)?;
        let cursor_y = line_top(&self.last_lines, line_index, line_height) + cursor_point.y;
        let target_y = cursor_y + line_height * delta as f32;
        if target_y < px(0.) {
            return Some(0);
        }
        if target_y >= total_height(&self.last_lines, line_height) {
            return Some(self.text().len());
        }
        let mut top = px(0.);
        let mut start = 0usize;
        for (index, line) in self.last_lines.iter().enumerate() {
            let height = line_height * (line.wrap_boundaries.len() + 1) as f32;
            if target_y < top + height || index + 1 == self.last_lines.len() {
                let local_y = (target_y - top).clamp(px(0.), (height - px(0.5)).max(px(0.)));
                let local_index = match line
                    .closest_index_for_position(point(cursor_point.x, local_y), line_height)
                {
                    Ok(index) | Err(index) => index,
                };
                return Some(self.content_offset(start + local_index));
            }
            top += height;
            start += line.text.len() + 1;
        }
        Some(self.text().len())
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.text().is_empty() || self.last_lines.is_empty() || self.last_line_height <= px(0.) {
            return 0;
        }
        let Some(bounds) = self.last_bounds.as_ref() else {
            return 0;
        };
        let line_height = self.last_line_height;
        let x = position.x - bounds.left() + self.scroll_x;
        let y = position.y - bounds.top() + self.scroll_y;
        if y < px(0.) {
            return 0;
        }
        let mut top = px(0.);
        let mut start = 0usize;
        for (index, line) in self.last_lines.iter().enumerate() {
            let height = line_height * (line.wrap_boundaries.len() + 1) as f32;
            if y < top + height || index + 1 == self.last_lines.len() {
                let local_y = (y - top).clamp(px(0.), (height - px(0.5)).max(px(0.)));
                let local_index =
                    match line.closest_index_for_position(point(x, local_y), line_height) {
                        Ok(index) | Err(index) => index,
                    };
                return self.content_offset(start + local_index);
            }
            top += height;
            start += line.text.len() + 1;
        }
        self.text().len()
    }
}

impl EventEmitter<TextChanged> for TextInput {}
impl EventEmitter<TextNavigation> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TextInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .w_full()
            .h_full()
            .overflow_hidden()
            .items_center()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(|this, _: &SelectHome, _, cx| this.select_to(0, cx)))
            .on_action(
                cx.listener(|this, _: &SelectEnd, _, cx| this.select_to(this.text().len(), cx)),
            )
            .on_action(cx.listener(Self::delete_to_start))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll_wheel(cx.listener(Self::on_scroll_wheel))
            .on_key_down(cx.listener(Self::on_key_down))
            .child(TextInput::element(cx.entity()))
    }
}

pub struct TextInputElement {
    input: Entity<TextInput>,
}

impl IntoElement for TextInputElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

pub struct PrepaintState {
    lines: Vec<WrappedLine>,
    scroll_x: Pixels,
    scroll_y: Pixels,
    cursor: Option<PaintQuad>,
    selection: Vec<PaintQuad>,
}

impl Element for TextInputElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = if self.input.read(cx).multiline {
            relative(1.).into()
        } else {
            window.line_height().into()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let is_placeholder = input.text().is_empty();
        let display_text: SharedString = if is_placeholder {
            input.placeholder.clone()
        } else if input.masked {
            std::iter::repeat_n(MASK_CHARACTER, input.text().chars().count())
                .collect::<String>()
                .into()
        } else {
            input.content.clone()
        };
        let style = window.text_style();
        let display_color = if is_placeholder {
            hsla(0., 0., 0.48, 1.)
        } else {
            style.color
        };
        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: display_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if !input.masked
            && let Some(marked_range) = input.marked_range.as_ref()
        {
            vec![
                TextRun {
                    len: marked_range.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked_range.end - marked_range.start,
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display_text.len() - marked_range.end,
                    ..run
                },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect()
        } else {
            vec![run]
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let visible_width = (bounds.size.width - px(2.)).max(px(0.));
        let wrap_width = input.multiline.then_some(visible_width);
        let lines: Vec<WrappedLine> = window
            .text_system()
            .shape_text(display_text, font_size, &runs, wrap_width, None)
            .map(|lines| lines.into_iter().collect())
            .unwrap_or_default();
        let cursor_index = if is_placeholder {
            0
        } else {
            input.display_offset(input.cursor_offset())
        };
        let (cursor_line, cursor_local) = locate_offset(&lines, cursor_index);
        let cursor_point = lines
            .get(cursor_line)
            .and_then(|line| line.position_for_index(cursor_local, line_height))
            .unwrap_or_default();
        let cursor_y = line_top(&lines, cursor_line, line_height) + cursor_point.y;
        let scroll_x = if input.multiline {
            px(0.)
        } else {
            let line_width = lines.first().map_or(px(0.), |line| line.width());
            input
                .scroll_x
                .min(cursor_point.x)
                .max(cursor_point.x - visible_width)
                .min((line_width - visible_width).max(px(0.)))
        };
        let scroll_y = if input.multiline {
            let max_scroll = (total_height(&lines, line_height) - bounds.size.height).max(px(0.));
            let scroll = if input.follow_caret {
                input
                    .scroll_y
                    .min(cursor_y)
                    .max(cursor_y + line_height - bounds.size.height)
            } else {
                input.scroll_y
            };
            scroll.clamp(px(0.), max_scroll)
        } else {
            px(0.)
        };
        let origin = point(bounds.left() - scroll_x, bounds.top() - scroll_y);
        let (selection, cursor) = if input.selected_range.is_empty() || is_placeholder {
            let cursor_bounds = if input.multiline {
                Bounds::new(
                    point(origin.x + cursor_point.x, origin.y + cursor_y),
                    gpui::size(px(1.5), line_height),
                )
            } else {
                Bounds::new(
                    point(origin.x + cursor_point.x, bounds.top()),
                    gpui::size(px(1.5), bounds.bottom() - bounds.top()),
                )
            };
            (Vec::new(), Some(fill(cursor_bounds, gpui::blue())))
        } else {
            let sel_start = input.display_offset(input.selected_range.start);
            let sel_end = input.display_offset(input.selected_range.end);
            let selection = if input.multiline {
                selection_quads(&lines, sel_start..sel_end, origin, line_height)
            } else {
                let line = lines.first();
                let x1 = line.map_or(px(0.), |line| line.unwrapped_layout.x_for_index(sel_start));
                let x2 = line.map_or(px(0.), |line| line.unwrapped_layout.x_for_index(sel_end));
                vec![fill(
                    Bounds::from_corners(
                        point(origin.x + x1, bounds.top()),
                        point(origin.x + x2, bounds.bottom()),
                    ),
                    rgba(0x337fc7aa),
                )]
            };
            (selection, None)
        };
        PrepaintState {
            lines,
            scroll_x,
            scroll_y,
            cursor,
            selection,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.input.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        if focus.is_focused(window) {
            for selection in prepaint.selection.drain(..) {
                window.paint_quad(selection);
            }
        }
        let line_height = window.line_height();
        let origin = point(
            bounds.left() - prepaint.scroll_x,
            bounds.top() - prepaint.scroll_y,
        );
        let mut top = px(0.);
        for line in &prepaint.lines {
            line.paint(
                point(origin.x, origin.y + top),
                line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            )
            .expect("paint input text");
            top += line_height * (line.wrap_boundaries.len() + 1) as f32;
        }
        if focus.is_focused(window)
            && let Some(cursor) = prepaint.cursor.take()
        {
            window.paint_quad(cursor);
        }
        self.input.update(cx, |input, _cx| {
            input.scroll_x = prepaint.scroll_x;
            input.scroll_y = prepaint.scroll_y;
            input.last_line_height = line_height;
            input.last_lines = std::mem::take(&mut prepaint.lines);
            input.last_bounds = Some(bounds);
        });
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = range_from_utf16(self.text(), &range_utf16);
        actual_range.replace(range_to_utf16(self.text(), &range));
        Some(self.text()[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        ignore_disabled_input: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        // Windows 输入法在 WM_IME_STARTCOMPOSITION 时以 false 查询插入点。
        // 面板拥有焦点时先把焦点交给搜索框，候选词提交前就能接收预编辑文本。
        if cfg!(windows)
            && !ignore_disabled_input
            && self
                .ime_focus_parent
                .as_ref()
                .is_some_and(|parent| parent.is_focused(window))
        {
            self.begin_input(window, cx);
        }
        Some(UTF16Selection {
            range: range_to_utf16(self.text(), &self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| range_to_utf16(self.text(), range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.marked_range.take().is_some() {
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Tab and Return belong to the panel or IME, never to the single-line field.
        if !self.multiline && matches!(text, "\t" | "\n" | "\r") {
            return;
        }
        self.begin_input(window, cx);
        let range = range_utf16
            .as_ref()
            .map(|range| range_from_utf16(self.text(), range))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
        let old_text = self.text().to_owned();
        let sanitized = if self.multiline {
            Some(
                text.replace("\r\n", "\n")
                    .replace('\r', "\n")
                    .replace('\t', " "),
            )
        } else if text.contains(['\n', '\r', '\t']) {
            Some(text.replace(['\n', '\r', '\t'], " "))
        } else {
            None
        };
        self.replace_range(range, sanitized.as_deref().unwrap_or(text));
        self.marked_range = None;
        if self.text() != old_text {
            self.emit_changed(cx);
        } else {
            cx.notify();
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.begin_input(window, cx);
        let range = range_utf16
            .as_ref()
            .map(|range| range_from_utf16(self.text(), range))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
        let old_text = self.text().to_owned();
        let start = range.start;
        self.replace_range(range, new_text);
        self.marked_range = if new_text.is_empty() {
            None
        } else {
            Some(start..start + new_text.len())
        };
        if let Some(selected) = new_selected_range_utf16.as_ref() {
            let relative = range_from_utf16(new_text, selected);
            self.selected_range = start + relative.start..start + relative.end;
            self.selection_reversed = false;
        }
        if self.text() != old_text {
            self.emit_changed(cx);
        } else {
            cx.notify();
        }
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        if self.last_lines.is_empty() {
            return None;
        }
        let line_height = window.line_height();
        let range = range_from_utf16(self.text(), &range_utf16);
        let start = self.display_offset(range.start);
        let end = self.display_offset(range.end);
        let (start_line, start_local) = locate_offset(&self.last_lines, start);
        let (end_line, end_local) = locate_offset(&self.last_lines, end);
        let start_point = self
            .last_lines
            .get(start_line)?
            .position_for_index(start_local, line_height)?;
        let end_point = self
            .last_lines
            .get(end_line)?
            .position_for_index(end_local, line_height)?;
        Some(Bounds::from_corners(
            point(
                element_bounds.left() - self.scroll_x + start_point.x,
                element_bounds.top() - self.scroll_y
                    + line_top(&self.last_lines, start_line, line_height)
                    + start_point.y,
            ),
            point(
                element_bounds.left() - self.scroll_x + end_point.x,
                element_bounds.top() - self.scroll_y
                    + line_top(&self.last_lines, end_line, line_height)
                    + end_point.y
                    + line_height,
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        self.last_bounds.as_ref()?;
        let byte_index = self.index_for_mouse_position(point);
        Some(byte_offset_to_utf16(self.text(), byte_index))
    }
}

fn locate_offset(lines: &[WrappedLine], offset: usize) -> (usize, usize) {
    let mut start = 0usize;
    for (index, line) in lines.iter().enumerate() {
        let end = start + line.text.len();
        if offset <= end || index + 1 == lines.len() {
            return (index, offset.saturating_sub(start).min(line.text.len()));
        }
        start = end + 1;
    }
    (0, 0)
}

fn line_top(lines: &[WrappedLine], index: usize, line_height: Pixels) -> Pixels {
    lines[..index].iter().fold(px(0.), |top, line| {
        top + line_height * (line.wrap_boundaries.len() + 1) as f32
    })
}

fn total_height(lines: &[WrappedLine], line_height: Pixels) -> Pixels {
    lines.iter().fold(px(0.), |height, line| {
        height + line_height * (line.wrap_boundaries.len() + 1) as f32
    })
}

fn selection_quads(
    lines: &[WrappedLine],
    selection: Range<usize>,
    origin: Point<Pixels>,
    line_height: Pixels,
) -> Vec<PaintQuad> {
    let mut quads = Vec::new();
    let mut start = 0usize;
    let mut top = px(0.);
    for line in lines {
        let len = line.text.len();
        let end = start + len;
        let selected_start = selection.start.max(start);
        let selected_end = selection.end.min(end);
        if selected_start < selected_end {
            let layout = &line.unwrapped_layout;
            let mut boundaries: Vec<(usize, Pixels)> =
                Vec::with_capacity(line.wrap_boundaries.len() + 1);
            for boundary in &line.wrap_boundaries {
                if let Some(glyph) = layout
                    .runs
                    .get(boundary.run_ix)
                    .and_then(|run| run.glyphs.get(boundary.glyph_ix))
                {
                    boundaries.push((glyph.index, glyph.position.x));
                }
            }
            boundaries.push((len, layout.width));
            let mut sub_start = 0usize;
            let mut sub_start_x = px(0.);
            for (sub_index, &(sub_end, sub_end_x)) in boundaries.iter().enumerate() {
                let from = selected_start.max(start + sub_start);
                let to = selected_end.min(start + sub_end);
                if from < to {
                    let x1 = if from == start + sub_start {
                        px(0.)
                    } else {
                        layout.x_for_index(from - start) - sub_start_x
                    };
                    let x2 = if to == start + sub_end {
                        sub_end_x - sub_start_x
                    } else {
                        layout.x_for_index(to - start) - sub_start_x
                    };
                    quads.push(fill(
                        Bounds::new(
                            point(
                                origin.x + x1,
                                origin.y + top + line_height * sub_index as f32,
                            ),
                            gpui::size((x2 - x1).max(px(1.)), line_height),
                        ),
                        rgba(0x337fc7aa),
                    ));
                }
                sub_start = sub_end;
                sub_start_x = sub_end_x;
            }
        }
        start = end + 1;
        top += line_height * (line.wrap_boundaries.len() + 1) as f32;
    }
    quads
}

fn clamp_char_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

fn byte_offset_to_utf16(text: &str, byte_offset: usize) -> usize {
    let byte_offset = clamp_char_boundary(text, byte_offset);
    text[..byte_offset].encode_utf16().count()
}

fn byte_offset_from_utf16(text: &str, utf16_offset: usize) -> usize {
    let mut byte_offset = 0;
    let mut units = 0;
    for ch in text.chars() {
        if units >= utf16_offset {
            break;
        }
        units += ch.len_utf16();
        byte_offset += ch.len_utf8();
    }
    byte_offset
}

fn range_to_utf16(text: &str, range: &Range<usize>) -> Range<usize> {
    byte_offset_to_utf16(text, range.start)..byte_offset_to_utf16(text, range.end)
}

fn range_from_utf16(text: &str, range: &Range<usize>) -> Range<usize> {
    let start = byte_offset_from_utf16(text, range.start);
    let end = byte_offset_from_utf16(text, range.end);
    start.min(end)..start.max(end)
}

fn previous_boundary(text: &str, offset: usize) -> usize {
    text.grapheme_indices(true)
        .rev()
        .find_map(|(index, _)| (index < offset).then_some(index))
        .unwrap_or(0)
}

fn next_boundary(text: &str, offset: usize) -> usize {
    text.grapheme_indices(true)
        .find_map(|(index, _)| (index > offset).then_some(index))
        .unwrap_or(text.len())
}

#[cfg(any(target_os = "macos", test))]
fn application_menus(chinese: bool) -> Vec<Menu> {
    let text = |english: &'static str, simplified_chinese: &'static str| {
        if chinese { simplified_chinese } else { english }
    };
    vec![
        Menu {
            name: "wdrop-dev".into(),
            items: vec![
                MenuItem::os_submenu(text("Services", "服务"), SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action(text("Quit wdrop-dev", "退出 wdrop-dev"), Quit),
            ],
        },
        Menu {
            name: text("Edit", "编辑").into(),
            items: vec![
                MenuItem::os_action(text("Undo", "撤销"), Undo, OsAction::Undo),
                MenuItem::os_action(text("Redo", "重做"), Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action(text("Cut", "剪切"), Cut, OsAction::Cut),
                MenuItem::os_action(text("Copy", "拷贝"), Copy, OsAction::Copy),
                MenuItem::os_action(text("Paste", "粘贴"), Paste, OsAction::Paste),
                MenuItem::os_action(text("Select All", "全选"), SelectAll, OsAction::SelectAll),
            ],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn passphrase_cursor_maps_bullets_to_mixed_width_input(cx: &mut gpui::TestAppContext) {
        let input = cx.new(|cx| TextInput::with_placeholder(cx, "".into(), true));
        input.update(cx, |input, cx| {
            input.set_text("a密🔑b", cx);
            for (index, offset) in [0, 1, 4, 8, 9].into_iter().enumerate() {
                let display = index * MASK_CHARACTER.len_utf8();
                assert_eq!(input.display_offset(offset), display);
                assert_eq!(input.content_offset(display), offset);
            }
        });
    }

    #[test]
    fn application_menus_expose_standard_editing_actions() {
        let menus = application_menus(true);
        assert_eq!(menus[0].name.as_ref(), "wdrop-dev");
        assert_eq!(menus[1].name.as_ref(), "编辑");
        let MenuItem::Action {
            action, os_action, ..
        } = &menus[1].items[5]
        else {
            panic!("Paste should be a menu action");
        };
        assert!(action.name().ends_with("::Paste"));
        assert!(matches!(*os_action, Some(OsAction::Paste)));
    }

    #[test]
    fn utf8_and_utf16_offsets_round_trip_for_ascii_cjk_and_emoji() {
        let text = "A界🦀e\u{301}";
        let byte_offsets = [0, 1, 4, 8, 9, 11];
        let utf16_offsets = [0, 1, 2, 4, 5, 6];
        for (byte, utf16) in byte_offsets.into_iter().zip(utf16_offsets) {
            assert_eq!(byte_offset_to_utf16(text, byte), utf16);
            assert_eq!(byte_offset_from_utf16(text, utf16), byte);
        }
    }

    #[test]
    fn utf16_offset_inside_surrogate_pair_clamps_to_the_end_of_that_scalar() {
        assert_eq!(byte_offset_from_utf16("🦀x", 1), "🦀".len());
        assert_eq!(byte_offset_from_utf16("🦀x", 2), "🦀".len());
    }

    #[test]
    fn utf16_ranges_map_to_the_exact_utf8_slice() {
        let text = "A👨‍👩‍👧‍👦中";
        let byte_range = range_from_utf16(text, &(1..12));
        assert_eq!(&text[byte_range.clone()], "👨‍👩‍👧‍👦");
        assert_eq!(range_to_utf16(text, &byte_range), 1..12);
    }

    #[test]
    fn grapheme_navigation_keeps_combining_and_zwj_sequences_together() {
        let text = "a e\u{301} 👨‍👩‍👧‍👦";
        let family_start = text.find('👨').unwrap();
        assert_eq!(previous_boundary(text, text.len()), family_start);
        assert_eq!(
            previous_boundary(text, family_start),
            text.rfind(' ').unwrap()
        );
        assert_eq!(
            next_boundary(text, text.find('e').unwrap()),
            text.find('e').unwrap() + "e\u{301}".len()
        );
    }
}
