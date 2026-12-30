//! Image canvas for desktop hosts without a VisionKit overlay.
use super::*;
use gpui::{
    ClickEvent, CursorStyle, Div, Pixels, Point, ScrollDelta, ScrollWheelEvent, Size, Stateful,
    canvas, fill,
};
use std::{sync::Arc, time::Duration};
use unicode_segmentation::UnicodeSegmentation;
use wdrop_platform::ImageTextWord;

#[derive(Clone, Copy)]
struct Viewport {
    natural: Size<Pixels>,
    zoom: Option<f32>,
    offset: Point<Pixels>,
}

impl Viewport {
    fn scale(&self, area: Size<Pixels>) -> f32 {
        self.zoom.unwrap_or_else(|| {
            let x = (area.width - px(24.)) / self.natural.width;
            let y = (area.height - px(24.)) / self.natural.height;
            x.min(y).clamp(0.01, 1.)
        })
    }

    fn limits(&self, area: Size<Pixels>) -> Point<Pixels> {
        let image = self.natural.map(|v| v * self.scale(area));
        point(
            (image.width - area.width).max(px(0.)),
            (image.height - area.height).max(px(0.)),
        ) * 0.5
    }

    fn pan(&mut self, delta: Point<Pixels>, area: Size<Pixels>) {
        let limit = self.limits(area);
        self.offset = (self.offset + delta).clamp(&(limit * -1.), &limit);
    }

    fn bounds(&self, area: Size<Pixels>) -> Bounds<Pixels> {
        let limit = self.limits(area);
        let offset = self.offset.clamp(&(limit * -1.), &limit);
        Bounds::centered_at(
            area.center() + offset,
            self.natural.map(|v| v * self.scale(area)),
        )
    }

    fn magnify(&mut self, scale: Option<f32>, anchor: Point<Pixels>, area: Size<Pixels>) {
        let old = self.scale(area);
        let center = self.bounds(area).center();
        self.zoom = scale.map(|value| value.clamp(0.01, 16.));
        self.offset = point(px(0.), px(0.));
        if self.zoom.is_some() {
            let delta = (anchor - area.center()) + (center - anchor) * (self.scale(area) / old);
            self.pan(delta, area);
        }
    }
}

struct Word {
    rect: Bounds<f32>,
    // Byte offsets at grapheme boundaries allow partial CJK and emoji selections.
    edges: Vec<usize>,
}

impl Word {
    fn range(&self) -> Range<usize> {
        self.edges[0]..self.edges[self.edges.len() - 1]
    }

    fn index(&self, x: f32) -> usize {
        let fraction = ((x - self.rect.left()) / self.rect.size.width).clamp(0., 1.);
        self.edges[(fraction * (self.edges.len() - 1) as f32).round() as usize]
    }

    fn highlight(&self, range: &Range<usize>) -> Option<Bounds<f32>> {
        let word = self.range();
        if word.end <= range.start || word.start >= range.end || range.is_empty() {
            return None;
        }
        let start = self.edges.partition_point(|&index| index < range.start);
        let end = self
            .edges
            .partition_point(|&index| index < range.end)
            .min(self.edges.len() - 1);
        let advance = self.rect.size.width / (self.edges.len() - 1) as f32;
        Some(Bounds::new(
            point(self.rect.left() + start as f32 * advance, self.rect.top()),
            size((end - start) as f32 * advance, self.rect.size.height),
        ))
    }
}

#[derive(Default)]
struct Selection {
    text: String,
    words: Vec<Word>,
    range: Range<usize>,
}

impl Selection {
    fn new(words: Vec<ImageTextWord>) -> Self {
        let mut result = Self::default();
        let mut previous = None;
        for word in words {
            let text = word.text.trim();
            if text.is_empty() || word.width <= 0. || word.height <= 0. {
                continue;
            }
            if let Some(line) = previous {
                if line != word.line {
                    result.text.push('\n');
                } else if !result.text.ends_with(is_cjk) && !text.starts_with(is_cjk) {
                    result.text.push(' ');
                }
            }
            let mut edges = text
                .grapheme_indices(true)
                .map(|(i, _)| result.text.len() + i)
                .collect::<Vec<_>>();
            result.text.push_str(text);
            edges.push(result.text.len());
            result.words.push(Word {
                rect: Bounds::new(point(word.left, word.top), size(word.width, word.height)),
                edges,
            });
            previous = Some(word.line);
        }
        result
    }

    fn hit(&self, at: Point<f32>) -> Option<&Word> {
        self.words.iter().find(|word| word.rect.contains(&at))
    }

    fn nearest(&self, at: Point<f32>, image: Size<Pixels>) -> Option<usize> {
        let distance = |word: &Word| {
            let p = at.clamp(&word.rect.origin, &word.rect.bottom_right());
            let dx = (at.x - p.x) * f32::from(image.width);
            let dy = (at.y - p.y) * f32::from(image.height);
            dx * dx + dy * dy
        };
        self.words
            .iter()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
            .map(|w| w.index(at.x))
    }
}

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3000}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ff01}'..='\u{ff60}' | '\u{20000}'..='\u{323af}')
}

fn relative(position: Point<Pixels>, bounds: Bounds<Pixels>) -> Point<f32> {
    let delta = position - bounds.origin;
    point(delta.x / bounds.size.width, delta.y / bounds.size.height)
}

fn on_screen(rect: Bounds<f32>, image: Bounds<Pixels>) -> Bounds<Pixels> {
    Bounds::new(
        image.origin
            + point(
                image.size.width * rect.left(),
                image.size.height * rect.top(),
            ),
        size(
            image.size.width * rect.size.width,
            image.size.height * rect.size.height,
        ),
    )
}

enum Drag {
    Pan(Point<Pixels>),
    Select(usize),
}

pub(super) struct ImageCanvas {
    viewport: Viewport,
    drag: Option<Drag>,
    selection: Selection,
    enabled: bool,
    checkerboard: bool,
    _recognition: Option<Task<()>>,
}

#[cfg(not(target_os = "macos"))]
fn recognize(image: std::sync::Weak<gpui::RenderImage>) -> Option<Vec<ImageTextWord>> {
    static RUNNING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = RUNNING.lock().ok()?;
    let image = image.upgrade()?;
    let size = image.size(0);
    let recognizer = wdrop_platform::SelectedTextRecognizer::new()?;
    // GPUI stores straight BGRA. Composite onto mid-gray to retain white and black text.
    let pixels = image
        .as_bytes(0)?
        .chunks_exact(4)
        .map(|p| {
            let luma = (29 * p[0] as u32 + 150 * p[1] as u32 + 77 * p[2] as u32) / 256;
            let alpha = p[3] as u32;
            ((luma * alpha + 128 * (255 - alpha)) / 255) as u8
        })
        .collect();
    drop(image);
    recognizer.preview_words(size.width.0 as u32, size.height.0 as u32, pixels)
}

impl Preview {
    pub(super) fn open_image(
        data: &mut PreviewData,
        _: &Window,
        cx: &mut Context<Self>,
    ) -> Option<ImageCanvas> {
        let is_image_file = data.item.is_file && data.media.pixels.is_some();
        if data.item.is_stack || !(data.item.kind == "image" || is_image_file) {
            return None;
        }
        let poster = data.media.thumbnail.as_ref()?;
        let natural = poster.size(0).map(|v| px(v.0 as f32));
        let recognition = (!data.media.is_animated()).then(|| {
            let image = Arc::downgrade(poster);
            cx.spawn(async move |weak, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                #[cfg(not(target_os = "macos"))]
                let words = cx.background_spawn(async move { recognize(image) }).await;
                #[cfg(target_os = "macos")]
                let words = image.upgrade().map(|_| Vec::new());
                if let Some(words) = words.filter(|words| !words.is_empty()) {
                    let selection = Selection::new(words);
                    let _ = weak.update(cx, |view, cx| {
                        if let Some(image) = &mut view.image {
                            image.selection = selection;
                            cx.notify();
                        }
                    });
                }
            })
        });
        Some(ImageCanvas {
            viewport: Viewport {
                natural,
                zoom: None,
                offset: Point::default(),
            },
            drag: None,
            selection: Selection::default(),
            enabled: true,
            checkerboard: false,
            _recognition: recognition,
        })
    }

    fn image_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(image) = &mut self.image else { return };
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let primary = mods.platform || mods.control;
        let area = window.viewport_size();
        let zoom = image.viewport.scale(area);
        if matches!(key, "escape" | "space") || (primary && key == "w") {
            self.dismiss(window, cx);
        } else if primary && !mods.alt {
            match key {
                "=" | "+" => image
                    .viewport
                    .magnify(Some(zoom * 1.25), area.center(), area),
                "-" => image
                    .viewport
                    .magnify(Some(zoom * 0.8), area.center(), area),
                "0" => image.viewport.magnify(None, area.center(), area),
                "a" if image.enabled && !mods.shift => {
                    image.selection.range = 0..image.selection.text.len()
                }
                "c" if image.enabled && !mods.shift => self.copy_image_selection(cx),
                _ => return,
            }
        } else {
            return;
        }
        cx.notify();
        cx.stop_propagation();
    }

    fn copy_image_selection(&mut self, cx: &mut Context<Self>) {
        if let Some(image) = &self.image
            && image.enabled
            && !image.selection.range.is_empty()
        {
            let selected = image.selection.text[image.selection.range.clone()].to_owned();
            self.copy_preview_text(&selected, cx);
        }
    }

    fn begin_drag(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(image) = &mut self.image else { return };
        window.focus(&self.focus);
        let area = window.viewport_size();
        let p = relative(event.position, image.viewport.bounds(area));
        image.drag = None;
        image.selection.range = 0..0;
        if image.enabled
            && let Some(word) = image.selection.hit(p)
        {
            if event.click_count == 2 {
                image.selection.range = word.range();
            } else {
                image.drag = Some(Drag::Select(word.index(p.x)));
            }
        } else if event.click_count == 2 {
            let scale = image.viewport.zoom.is_none().then_some(1.);
            image.viewport.magnify(scale, event.position, area);
        } else {
            image.drag = Some(Drag::Pan(event.position));
        }
        cx.notify();
    }

    fn drag_image(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(image) = &mut self.image else { return };
        if !event.dragging() {
            image.drag = None;
            return;
        }
        let area = window.viewport_size();
        match &mut image.drag {
            Some(Drag::Pan(last)) => {
                image.viewport.pan(event.position - *last, area);
                *last = event.position;
            }
            Some(Drag::Select(anchor)) => {
                let bounds = image.viewport.bounds(area);
                if let Some(end) = image
                    .selection
                    .nearest(relative(event.position, bounds), bounds.size)
                {
                    image.selection.range = end.min(*anchor)..end.max(*anchor);
                }
            }
            None => return,
        }
        cx.notify();
    }

    fn end_drag(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        if let Some(image) = &mut self.image {
            image.drag = None;
        }
    }

    fn image_menu(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(image) = &mut self.image else { return };
        let p = relative(
            event.position,
            image.viewport.bounds(window.viewport_size()),
        );
        if !image.enabled {
            return;
        }
        let Some(word) = image.selection.hit(p) else {
            return;
        };
        if !image.selection.range.contains(&word.index(p.x)) {
            image.selection.range = word.range();
        }
        let entries = vec![
            MenuEntry::Item(
                localized("Copy", self.chinese, false).to_owned(),
                false,
                false,
            ),
            MenuEntry::Item(
                localized("Select All", self.chinese, false).to_owned(),
                true,
                false,
            ),
        ];
        cx.notify();
        cx.spawn(async move |weak, cx| {
            if let Some(all) = Platform::popup(entries).await {
                let _ = weak.update(cx, |view, cx| {
                    if all
                        && let Some(image) = &mut view.image
                        && image.enabled
                    {
                        image.selection.range = 0..image.selection.text.len();
                        cx.notify();
                    } else if !all {
                        view.copy_image_selection(cx);
                    }
                });
            }
        })
        .detach();
    }
}

enum PreviewLabel {
    Text(String),
    Icon(&'static str),
}

#[derive(Clone, Copy)]
enum Action {
    Out,
    Actual,
    In,
    Fit,
    Grid,
    Text,
}

impl ImageCanvas {
    fn apply(&mut self, action: Action, area: Size<Pixels>) {
        self.drag = None;
        let zoom = self.viewport.scale(area);
        let scale = match action {
            Action::Out => Some(zoom * 0.8),
            Action::In => Some(zoom * 1.25),
            Action::Actual => ((zoom - 1.).abs() > 0.01).then_some(1.),
            Action::Fit => None,
            Action::Grid => {
                self.checkerboard = !self.checkerboard;
                return;
            }
            Action::Text => {
                self.enabled = !self.enabled;
                self.selection.range = 0..0;
                return;
            }
        };
        self.viewport.magnify(scale, area.center(), area);
    }

    fn controls(
        &self,
        chinese: bool,
        dark: bool,
        area: Size<Pixels>,
        cx: &mut Context<Preview>,
    ) -> impl IntoElement {
        let button = |id: &'static str,
                      title: &'static str,
                      label: PreviewLabel,
                      width: f32,
                      action: Action,
                      selected: bool| {
            let tint = if selected {
                rgb(0x0a84ff)
            } else {
                primary_text_color(dark)
            };
            let content = match label {
                PreviewLabel::Text(text) => div().child(text).into_any_element(),
                PreviewLabel::Icon(name) => div()
                    .text_color(tint)
                    .child(crate::tinted_symbol(name, tint, 15.))
                    .into_any_element(),
            };
            div()
                .id(id)
                .debug_selector(move || id.into())
                .w(px(width))
                .h(px(32.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(tint)
                .feedback(tab_track_color(dark), 16.)
                .tooltip(management_settings::controls::help(
                    localized(title, chinese, false).to_owned(),
                    dark,
                ))
                .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| {
                    window.focus(&view.focus);
                    if let Some(image) = &mut view.image {
                        image.apply(action, window.viewport_size());
                        cx.notify();
                    }
                }))
                .child(content)
        };
        let separator = || div().w(px(1.)).h(px(18.)).bg(card_border_color(dark));
        let percent = format!("{}%", (self.viewport.scale(area) * 100.).round() as i32);
        let bar = div()
            .absolute()
            .bottom(px(20.))
            .w_full()
            .flex()
            .justify_center()
            .child(
                div()
                    .id("image-controls")
                    .occlude()
                    .cursor(CursorStyle::Arrow)
                    .h(px(48.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded_full()
                    .shadow_md()
                    .bg(sheet_surface_color(dark))
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .gap(px(4.))
                            .child(button(
                                "preview-zoom-out",
                                "Zoom Out",
                                PreviewLabel::Icon("minus.magnifyingglass"),
                                32.,
                                Action::Out,
                                false,
                            ))
                            .child(button(
                                "preview-actual-size",
                                "Actual Size",
                                PreviewLabel::Text(percent),
                                56.,
                                Action::Actual,
                                false,
                            ))
                            .child(button(
                                "preview-zoom-in",
                                "Zoom In",
                                PreviewLabel::Icon("plus.magnifyingglass"),
                                32.,
                                Action::In,
                                false,
                            )),
                    )
                    .child(separator())
                    .child(button(
                        "preview-zoom-reset",
                        "Fit to Window",
                        PreviewLabel::Text(localized("Fit to Window", chinese, false).into()),
                        92.,
                        Action::Fit,
                        false,
                    ))
                    .child(separator())
                    .child(button(
                        "preview-grid",
                        "Transparency Grid",
                        PreviewLabel::Icon("checkerboard.rectangle"),
                        32.,
                        Action::Grid,
                        self.checkerboard,
                    ))
                    .when(!self.selection.words.is_empty(), |bar| {
                        bar.child(button(
                            "preview-select-text",
                            "Select Text",
                            PreviewLabel::Text(localized("Select Text", chinese, false).into()),
                            84.,
                            Action::Text,
                            self.enabled,
                        ))
                    }),
            );
        motion::enter("image-tools", motion::SNAPPY, move |amount| {
            bar.opacity(amount.clamp(0., 1.))
                .bottom(px(20. - motion::distance(6. * (1. - amount))))
        })
    }

    pub(super) fn render(
        &self,
        root: Stateful<Div>,
        view: &Preview,
        dark: bool,
        window: &Window,
        cx: &mut Context<Preview>,
    ) -> impl IntoElement {
        let area = window.viewport_size();
        let bounds = self.viewport.bounds(area);
        let can_pan = self.viewport.limits(area) != Point::default();
        let mut surface = root
            .relative()
            .overflow_hidden()
            .debug_selector(|| "preview-image".into())
            .on_key_down(cx.listener(Preview::image_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Preview::begin_drag))
            .on_mouse_down(MouseButton::Right, cx.listener(Preview::image_menu))
            .on_mouse_move(cx.listener(Preview::drag_image))
            .on_mouse_up(MouseButton::Left, cx.listener(Preview::end_drag))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Preview::end_drag))
            .on_scroll_wheel(cx.listener(|view, event: &ScrollWheelEvent, window, cx| {
                let Some(image) = &mut view.image else { return };
                let area = window.viewport_size();
                let delta = match event.delta {
                    ScrollDelta::Lines(delta) => delta.y * 0.08,
                    ScrollDelta::Pixels(delta)
                        if event.modifiers.alt
                            || event.modifiers.control
                            || event.modifiers.platform =>
                    {
                        f32::from(delta.y) * 0.01
                    }
                    ScrollDelta::Pixels(delta) => {
                        image.viewport.pan(delta, area);
                        cx.notify();
                        return;
                    }
                };
                if delta != 0. {
                    let scale = image.viewport.scale(area) * delta.clamp(-1., 1.).exp();
                    image.viewport.magnify(Some(scale), event.position, area);
                    cx.notify();
                }
            }));
        if self.checkerboard {
            surface = surface.child(
                canvas(
                    |_, _, _| (),
                    move |area, _, window, _| {
                        let (light, shade) = if dark {
                            (0x3d3d3d, 0x2b2b2b)
                        } else {
                            (0xf5f5f5, 0xdbdbdb)
                        };
                        window.paint_quad(fill(area, rgb(light)));
                        for y in 0..(f32::from(area.size.height) / 10.).ceil() as usize {
                            for x in ((y % 2)..(f32::from(area.size.width) / 10.).ceil() as usize)
                                .step_by(2)
                            {
                                let origin = point(px(x as f32 * 10.), px(y as f32 * 10.));
                                window.paint_quad(fill(
                                    Bounds::new(origin, size(px(10.), px(10.))),
                                    rgb(shade),
                                ));
                            }
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
        }
        let mut picture = div()
            .absolute()
            .left(bounds.left())
            .top(bounds.top())
            .w(bounds.size.width)
            .h(bounds.size.height)
            .cursor(if can_pan {
                CursorStyle::OpenHand
            } else {
                CursorStyle::Arrow
            })
            .children(view.data.media.preview_image(false, true));
        if self.enabled {
            for word in &self.selection.words {
                let rect = on_screen(word.rect, bounds);
                if !rect.intersects(&Bounds::new(Point::default(), area)) {
                    continue;
                }
                picture = picture.child(
                    div()
                        .absolute()
                        .cursor_text()
                        .left(rect.left() - bounds.left())
                        .top(rect.top() - bounds.top())
                        .w(rect.size.width)
                        .h(rect.size.height),
                );
                if let Some(highlight) = word.highlight(&self.selection.range) {
                    let selected = on_screen(highlight, bounds);
                    picture = picture.child(
                        div()
                            .absolute()
                            .bg(rgba(0x0a84ff60))
                            .left(selected.left() - bounds.left())
                            .top(selected.top() - bounds.top())
                            .w(selected.size.width)
                            .h(selected.size.height),
                    );
                }
            }
        }
        surface
            .child(picture)
            .child(self.controls(view.chinese, dark, area, cx))
    }
}
