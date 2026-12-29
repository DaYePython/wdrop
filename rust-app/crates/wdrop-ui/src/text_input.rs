use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, KeyBinding,
    LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point,
    Render, ShapedLine, SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window,
    actions, div, fill, hsla, point, prelude::*, px, relative, rgba,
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
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
    masked: bool,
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
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
            masked,
            undo: Vec::new(),
            redo: Vec::new(),
        }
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

    pub(crate) fn clear_if_masked(&mut self, cx: &mut Context<Self>) {
        if self.masked {
            self.set_text("", cx);
        }
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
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
            range.start = 0;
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
        let offset = clamp_char_boundary(self.text(), offset);
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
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
        if !self.is_composing() {
            cx.emit(TextNavigation {
                delta: -1,
                extend: false,
            });
        }
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if !self.is_composing() {
            cx.emit(TextNavigation {
                delta: 1,
                extend: false,
            });
        }
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        if !self.is_composing() {
            cx.emit(TextNavigation {
                delta: -1,
                extend: true,
            });
        }
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        if !self.is_composing() {
            cx.emit(TextNavigation {
                delta: 1,
                extend: true,
            });
        }
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.select_all_text(cx);
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.text().len(), cx);
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace_text_in_range(None, &text.replace(['\n', '\r'], " "), window, cx);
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

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.text().is_empty() {
            return 0;
        }
        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref())
        else {
            return 0;
        };
        if position.y < bounds.top() {
            return 0;
        }
        if position.y > bounds.bottom() {
            return self.text().len();
        }
        self.content_offset(line.closest_index_for_x(position.x - bounds.left() + self.scroll_x))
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
    line: Option<ShapedLine>,
    scroll_x: Pixels,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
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
        style.size.height = window.line_height().into();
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
        let line = window
            .text_system()
            .shape_line(display_text, font_size, &runs, None);
        let cursor_index = if is_placeholder {
            0
        } else {
            input.display_offset(input.cursor_offset())
        };
        let cursor_x = line.x_for_index(cursor_index);
        let visible_width = (bounds.size.width - px(2.)).max(px(0.));
        let scroll_x = input
            .scroll_x
            .min(cursor_x)
            .max(cursor_x - visible_width)
            .min((line.width - visible_width).max(px(0.)));
        let left = bounds.left() - scroll_x;
        let (selection, cursor) = if input.selected_range.is_empty() || is_placeholder {
            (
                None,
                Some(fill(
                    Bounds::new(
                        point(left + cursor_x, bounds.top()),
                        gpui::size(px(1.5), bounds.bottom() - bounds.top()),
                    ),
                    gpui::blue(),
                )),
            )
        } else {
            let sel_start = input.display_offset(input.selected_range.start);
            let sel_end = input.display_offset(input.selected_range.end);
            (
                Some(fill(
                    Bounds::from_corners(
                        point(left + line.x_for_index(sel_start), bounds.top()),
                        point(left + line.x_for_index(sel_end), bounds.bottom()),
                    ),
                    rgba(0x337fc7aa),
                )),
                None,
            )
        };
        PrepaintState {
            line: Some(line),
            scroll_x,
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
        if focus.is_focused(window)
            && let Some(selection) = prepaint.selection.take()
        {
            window.paint_quad(selection);
        }
        let line = prepaint.line.take().expect("prepaint creates a line");
        line.paint(
            point(bounds.left() - prepaint.scroll_x, bounds.top()),
            window.line_height(),
            window,
            cx,
        )
        .expect("paint search input text");
        if focus.is_focused(window)
            && let Some(cursor) = prepaint.cursor.take()
        {
            window.paint_quad(cursor);
        }
        self.input.update(cx, |input, _cx| {
            input.scroll_x = prepaint.scroll_x;
            input.last_layout = Some(line);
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
        if matches!(text, "\t" | "\n" | "\r") {
            return;
        }
        self.begin_input(window, cx);
        let range = range_utf16
            .as_ref()
            .map(|range| range_from_utf16(self.text(), range))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
        let old_text = self.text().to_owned();
        if text.contains(['\n', '\r', '\t']) {
            self.replace_range(range, &text.replace(['\n', '\r', '\t'], " "));
        } else {
            self.replace_range(range, text);
        }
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
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let line = self.last_layout.as_ref()?;
        let range = range_from_utf16(self.text(), &range_utf16);
        Some(Bounds::from_corners(
            point(
                element_bounds.left() - self.scroll_x
                    + line.x_for_index(self.display_offset(range.start)),
                element_bounds.top(),
            ),
            point(
                element_bounds.left() - self.scroll_x
                    + line.x_for_index(self.display_offset(range.end)),
                element_bounds.bottom(),
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let bounds = self.last_bounds.as_ref()?;
        let line = self.last_layout.as_ref()?;
        let local = bounds.localize(&point)?;
        let byte_index = line.index_for_x(local.x + self.scroll_x)?;
        Some(byte_offset_to_utf16(
            self.text(),
            self.content_offset(byte_index),
        ))
    }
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
