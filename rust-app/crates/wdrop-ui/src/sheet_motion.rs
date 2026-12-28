use super::*;
use motion::Tween;
use std::ops::Range;

type Identity = (i64, Option<uuid::Uuid>);

pub(super) struct Reflow {
    pub progress: Tween,
    pub origins: HashMap<Identity, Option<usize>>,
    pub removed: Vec<(usize, ItemSummary)>,
}

impl Reflow {
    pub(super) fn between(
        old: &[ItemSummary],
        new: &[ItemSummary],
        visible: Range<usize>,
        cx: &App,
    ) -> Option<Self> {
        let key = |item: &ItemSummary| (item.row_id, item.id);
        let mut positions: HashMap<_, _> = old
            .iter()
            .enumerate()
            .map(|(index, item)| (key(item), index))
            .collect();
        let mut origins = HashMap::new();
        let mut inserted = false;
        for (index, item) in new.iter().enumerate() {
            let from = positions.remove(&key(item));
            if visible.contains(&index) && from != Some(index) {
                inserted |= from.is_none();
                origins.insert(key(item), from);
            }
        }
        let deleted = positions.values().any(|index| visible.contains(index));
        let removed: Vec<_> = positions
            .into_values()
            .filter(|index| visible.contains(index) && !old[*index].is_sensitive)
            .map(|index| (index, old[index].clone()))
            .collect();
        if !inserted && !deleted {
            return None;
        }
        let now = cx.background_executor().now();
        let mut progress = Tween::at(0., now);
        progress.to(
            1.,
            if inserted {
                motion::INSERT
            } else {
                motion::REMOVE
            },
            now,
        );
        Some(Self {
            progress,
            origins,
            removed,
        })
    }
}

#[derive(Default)]
pub(super) struct SheetMotion {
    presentation: Option<Tween>,
    dismissal: Option<Task<()>>,
    pub(super) scroll: Option<Tween>,
    pub(super) results: Option<Tween>,
    pub(super) displayed: Option<Browse>,
    pub(super) stack_direction: f32,
    pub(super) visible: Range<usize>,
    pub(super) reflow: Option<Reflow>,
}

impl SheetMotion {
    pub(super) fn exiting(&self) -> bool {
        self.dismissal.is_some()
    }

    pub(super) fn replace_results(&mut self, direction: f32, cx: &App) {
        self.reflow = None;
        let now = cx.background_executor().now();
        let mut progress = Tween::at(0., now);
        progress.to(
            1.,
            if direction == 0. {
                motion::FADE
            } else {
                motion::BADGE
            },
            now,
        );
        self.results = Some(progress);
        self.stack_direction = direction;
        self.scroll = None;
    }
}

impl SheetWindow {
    pub(super) fn begin_presentation(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.native {
            return;
        }
        let now = cx.background_executor().now();
        let mut progress = self
            .motion
            .presentation
            .unwrap_or_else(|| Tween::at(0., now));
        self.motion.dismissal = None;
        progress.to(
            1.,
            if motion::reduced() {
                motion::FADE
            } else {
                motion::PRESENT
            },
            now,
        );
        self.motion.presentation = Some(progress);
        window.set_background_appearance(WindowBackgroundAppearance::Transparent);
    }

    pub(super) fn slide_out(&mut self, window: &Window, cx: &mut Context<Self>) -> motion::Spec {
        let now = cx.background_executor().now();
        let spec = if motion::reduced() {
            motion::FADE
        } else {
            motion::DISMISS
        };
        let mut progress = self
            .motion
            .presentation
            .unwrap_or_else(|| Tween::at(1., now));
        progress.to(0., spec, now);
        self.motion.presentation = Some(progress);
        self.motion.scroll = None;
        window.set_background_appearance(WindowBackgroundAppearance::Transparent);
        cx.notify();
        spec
    }

    pub(super) fn begin_dismissal(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.native {
            self.finish_hiding(cx);
            return;
        }
        let spec = self.slide_out(window, cx);
        self.motion.dismissal = Some(cx.spawn_in(window, async move |weak, cx| {
            cx.background_executor().timer(spec.duration()).await;
            let _ = weak.update_in(cx, |sheet, window, cx| {
                if sheet.shown || !sheet.motion.exiting() {
                    return;
                }
                if let Err(error) = Platform::finish_sheet_dismissal(window) {
                    eprintln!("Cannot hide Sheet: {error}");
                }
                sheet.finish_hiding(cx);
            });
        }));
    }

    pub(super) fn presentation(&mut self, window: &Window, cx: &App) -> (f32, f32) {
        let Some(progress) = self.motion.presentation else {
            return (0., 1.);
        };
        let now = cx.background_executor().now();
        let amount = progress.draw(window, now);
        if !progress.running(now) && self.shown && amount == 1. {
            window.set_background_appearance(WindowBackgroundAppearance::Blurred);
            self.motion.presentation = None;
        }
        if motion::reduced() {
            (0., amount.clamp(0., 1.))
        } else {
            ((1. - amount).max(-0.012) * self.layout.window_height(), 1.)
        }
    }

    pub(super) fn scroll_to_selection(&mut self, cx: &App) {
        let Some(index) = self.selection.current() else {
            return;
        };
        let viewport = self.scroll.bounds();
        let Some(card) = self.scroll.bounds_for_item(index) else {
            self.reveal_selection();
            return;
        };
        if motion::reduced() || card.size.width >= viewport.size.width {
            self.reveal_selection();
            return;
        }
        let offset = self.scroll.offset().x;
        let target = offset.clamp(
            viewport.left() - card.left(),
            viewport.right() - card.right(),
        );
        let now = cx.background_executor().now();
        let mut scroll = self
            .motion
            .scroll
            .unwrap_or_else(|| Tween::at(offset.into(), now));
        scroll.to(target.into(), motion::SCROLL, now);
        self.motion.scroll = Some(scroll);
    }
}
