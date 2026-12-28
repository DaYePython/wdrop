use gpui::{
    AnyElement, App, Bounds, BoxShadow, Div, ElementId, HitboxBehavior, Pixels, Rgba, Stateful,
    Window, canvas, div, fill, point, prelude::*, px, rgba,
};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
enum Curve {
    EaseOut,
    EaseIn,
    Smooth,
    Linear,
    Spring(f32),
}

#[derive(Clone, Copy)]
pub(crate) struct Spec(u64, Curve);

pub(crate) const PRESS: Spec = Spec(100, Curve::EaseOut);
pub(crate) const HOVER: Spec = Spec(150, Curve::EaseOut);
pub(crate) const FADE: Spec = Spec(160, Curve::Smooth);
pub(crate) const SNAPPY: Spec = Spec(200, Curve::Spring(0.12));
pub(crate) const SELECTION: Spec = Spec(240, Curve::Spring(0.35));
pub(crate) const BADGE: Spec = Spec(220, Curve::Spring(0.3));
pub(crate) const PRESENT: Spec = Spec(250, Curve::Spring(0.15));
pub(crate) const DISMISS: Spec = Spec(200, Curve::EaseIn);
pub(crate) const NAVIGATION: Spec = Spec(360, Curve::Spring(0.25));
pub(crate) const SEARCH: Spec = Spec(300, Curve::Spring(0.15));
pub(crate) const INSERT: Spec = Spec(300, Curve::Spring(0.));
pub(crate) const REMOVE: Spec = Spec(260, Curve::Smooth);
pub(crate) const SCROLL: Spec = Spec(200, Curve::EaseOut);
pub(crate) const PROGRESS: Spec = Spec(250, Curve::Linear);

impl Spec {
    pub(crate) fn duration(self) -> Duration {
        Duration::from_millis(self.0)
    }
}

pub(crate) fn reduced() -> bool {
    #[cfg(test)]
    if let Some(value) = REDUCED_OVERRIDE.get() {
        return value;
    }
    thread_local! {
        static CACHE: Cell<Option<(Instant, bool)>> = const { Cell::new(None) };
    }
    if let Some((checked, value)) = CACHE.get()
        && checked.elapsed() < Duration::from_millis(200)
    {
        return value;
    }
    let value = crate::Platform::prefers_reduced_motion();
    CACHE.set(Some((Instant::now(), value)));
    value
}

#[cfg(test)]
thread_local! {
    pub(crate) static REDUCED_OVERRIDE: Cell<Option<bool>> = const { Cell::new(None) };
}

#[derive(Clone, Copy)]
pub(crate) struct Tween {
    start: f32,
    velocity: f32,
    end: f32,
    since: Instant,
    spec: Spec,
}

impl Tween {
    pub(crate) fn at(value: f32, now: Instant) -> Self {
        Self {
            start: value,
            velocity: 0.,
            end: value,
            since: now,
            spec: FADE,
        }
    }

    pub(crate) fn to(&mut self, target: f32, spec: Spec, now: Instant) {
        if self.end == target {
            return;
        }
        let (start, velocity) = self.sample(now);
        *self = Self {
            start,
            velocity,
            end: target,
            since: now,
            spec,
        };
    }

    pub(crate) fn running(&self, now: Instant) -> bool {
        (self.start != self.end || self.velocity != 0.)
            && now.saturating_duration_since(self.since) < self.spec.duration()
    }

    fn sample(&self, now: Instant) -> (f32, f32) {
        if !self.running(now) {
            return (self.end, 0.);
        }
        let duration = self.spec.duration().as_secs_f32();
        let time = now.saturating_duration_since(self.since).as_secs_f32() / duration;
        let left = 1. - time;
        let (progress, slope) = match self.spec.1 {
            Curve::EaseIn => (time * time, 2. * time),
            Curve::EaseOut => (1. - left.powi(3), 3. * left.powi(2)),
            Curve::Smooth => (time * time * (3. - 2. * time), 6. * time * left),
            Curve::Linear => (time, 1.),
            Curve::Spring(bounce) => {
                let strength = 6. + 16. * bounce;
                let shape = 1. + 3. * time - strength * time * time;
                let derivative = 3. - 2. * strength * time;
                (
                    1. - left.powi(3) * shape,
                    left.powi(2) * (3. * shape - left * derivative),
                )
            }
        };
        let carry = match self.spec.1 {
            Curve::Spring(_) | Curve::EaseIn => self.velocity,
            _ => 0.,
        };
        let distance = self.end - self.start;
        (
            self.start + distance * progress + carry * duration * time * left.powi(3),
            distance * slope / duration + carry * left.powi(2) * (1. - 4. * time),
        )
    }

    pub(crate) fn draw(&self, window: &Window, now: Instant) -> f32 {
        if self.running(now) {
            window.request_animation_frame();
        }
        self.sample(now).0
    }
}

pub(crate) fn mix(from: Rgba, to: Rgba, progress: f32) -> Rgba {
    let lerp = |start: f32, end: f32| start + (end - start) * progress.clamp(0., 1.);
    Rgba {
        r: lerp(from.r, to.r),
        g: lerp(from.g, to.g),
        b: lerp(from.b, to.b),
        a: lerp(from.a, to.a),
    }
}

pub(crate) fn value(
    window: &mut Window,
    cx: &App,
    key: impl Into<ElementId>,
    target: f32,
    spec: Spec,
) -> f32 {
    interpolate(window, cx, key.into(), None, target, spec)
}

fn interpolate(
    window: &mut Window,
    cx: &App,
    key: ElementId,
    initial: Option<f32>,
    target: f32,
    spec: Spec,
) -> f32 {
    let now = cx.background_executor().now();
    window.with_global_id(key, |id, window| {
        window.with_element_state(id, |state: Option<Tween>, window| {
            let mut tween = state.unwrap_or_else(|| Tween::at(initial.unwrap_or(target), now));
            if reduced() {
                if initial.is_some() {
                    tween.to(target, FADE, now);
                } else {
                    tween = Tween::at(target, now);
                }
            } else {
                tween.to(target, spec, now);
            }
            (tween.draw(window, now), tween)
        })
    })
}

pub(crate) fn changed<Key: PartialEq + 'static>(
    window: &mut Window,
    cx: &App,
    key: &'static str,
    revision: Key,
    animate_first: bool,
) -> f32 {
    let now = cx.background_executor().now();
    window.with_global_id(key.into(), |id, window| {
        window.with_element_state(id, |state: Option<(Key, Tween)>, window| {
            let tween = match state {
                Some((previous, tween)) if previous == revision => tween,
                None if !animate_first => Tween::at(1., now),
                _ => {
                    let mut tween = Tween::at(0., now);
                    tween.to(1., FADE, now);
                    tween
                }
            };
            (tween.draw(window, now), (revision, tween))
        })
    })
}

#[derive(IntoElement)]
struct Animated {
    key: ElementId,
    initial: Option<f32>,
    target: f32,
    spec: Spec,
    build: Box<dyn FnOnce(f32) -> AnyElement>,
}

impl RenderOnce for Animated {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        (self.build)(interpolate(
            window,
            cx,
            self.key,
            self.initial,
            self.target,
            self.spec,
        ))
    }
}

pub(crate) fn animate<Output: IntoElement>(
    key: impl Into<ElementId>,
    target: f32,
    spec: Spec,
    build: impl FnOnce(f32) -> Output + 'static,
) -> impl IntoElement {
    Animated {
        key: key.into(),
        initial: None,
        target,
        spec,
        build: Box::new(move |amount| build(amount).into_any_element()),
    }
}

pub(crate) fn enter<Output: IntoElement>(
    key: impl Into<ElementId>,
    spec: Spec,
    build: impl FnOnce(f32) -> Output + 'static,
) -> impl IntoElement {
    Animated {
        key: key.into(),
        initial: Some(0.),
        target: 1.,
        spec,
        build: Box::new(move |amount| build(amount).into_any_element()),
    }
}

pub(crate) fn distance(points: f32) -> f32 {
    if reduced() { 0. } else { points }
}

pub(crate) fn presence<Content: Clone + 'static>(
    window: &mut Window,
    cx: &App,
    key: &'static str,
    current: Option<Content>,
    spec: Spec,
) -> Option<(Content, f32)> {
    window.with_id(key, |window| {
        let target = current.is_some() as u8 as f32;
        let amount = value(window, cx, "visibility", target, spec).clamp(0., 1.);
        window.with_global_id("content".into(), |id, window| {
            window.with_element_state(id, |previous: Option<Option<Content>>, _| {
                let content = if amount > 0. {
                    current.or(previous.flatten())
                } else {
                    current
                };
                (content.clone().map(|item| (item, amount)), content)
            })
        })
    })
}

pub(crate) fn chevron(expanded: bool, points: f32, degrees: f32) -> impl IntoElement {
    animate(
        "chevron-turn",
        expanded as u8 as f32,
        SNAPPY,
        move |progress| {
            let angle = (degrees * progress / 6.).round() * 6.;
            crate::symbol::rotated_symbol_canvas(
                if degrees == 90. {
                    "chevron.right"
                } else {
                    "chevron.down"
                },
                points,
                crate::SymbolWeight::Bold,
                angle,
            )
            .w(px(points + 2.))
            .h(px(16.))
        },
    )
}

pub(crate) fn notice(window: &mut Window, cx: &App, text: Option<&str>) -> Option<(String, f32)> {
    let now = cx.background_executor().now();
    window.with_global_id("notice".into(), |id, window| {
        window.with_element_state(id, |state: Option<(String, Tween)>, window| {
            let (mut title, mut alpha) =
                state.unwrap_or_else(|| (String::new(), Tween::at(0., now)));
            if let Some(text) = text {
                if title != text {
                    title = text.to_owned();
                    alpha = Tween::at(0., now);
                }
                alpha.to(1., SCROLL, now);
            } else {
                alpha.to(0., DISMISS, now);
            }
            let opacity = alpha.draw(window, now).clamp(0., 1.);
            if text.is_none() && !alpha.running(now) {
                title.clear();
            }
            let result = (!title.is_empty()).then(|| (title.clone(), opacity));
            (result, (title, alpha))
        })
    })
}

#[derive(IntoElement)]
pub(crate) struct Label(pub String);

impl RenderOnce for Label {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let progress = changed(window, cx, "label", self.0.clone(), false);
        div().min_w_0().truncate().opacity(progress).child(self.0)
    }
}

#[derive(Clone, Default)]
pub(crate) struct Pill(Rc<Cell<Option<Bounds<Pixels>>>>);

impl Pill {
    pub(crate) fn anchor(&self) -> impl IntoElement + use<> {
        let target = self.0.clone();
        canvas(
            move |bounds, _, _| target.set(Some(bounds)),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    pub(crate) fn background(&self, color: Rgba, spec: Spec) -> impl IntoElement + use<> {
        let target = self.0.clone();
        canvas(
            |_, _, _| (),
            move |track, _, window, cx| {
                let Some(mut bounds) = target.get() else {
                    return;
                };
                let offset = f32::from(bounds.left() - track.center().x);
                let width = f32::from(bounds.size.width);
                bounds.origin.x =
                    track.center().x + px(value(window, cx, "pill-left", offset, spec));
                bounds.size.width = px(value(window, cx, "pill-width", width, spec).max(0.));
                let mut color = color;
                if reduced() {
                    color.a *= changed(window, cx, "pill-fade", (offset, width), false);
                }
                let radius = bounds.size.height / 2.;
                window.paint_shadows(
                    bounds,
                    radius.into(),
                    &[BoxShadow {
                        color: rgba(0x00000019).into(),
                        offset: point(px(0.), px(1.)),
                        blur_radius: px(1.),
                        spread_radius: px(0.),
                    }],
                );
                window.paint_quad(fill(bounds, color).corner_radii(radius));
            },
        )
        .absolute()
        .inset_0()
    }
}

pub(crate) trait Feedback {
    fn feedback(self, color: Rgba, radius: f32) -> Self;
}

impl Feedback for Stateful<Div> {
    fn feedback(self, color: Rgba, radius: f32) -> Self {
        self.hover(|style| style)
            .active(|style| style.opacity(0.78))
            .child(
                canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |bounds, hitbox, window, cx| {
                        let hovered = hitbox.is_hovered(window);
                        let amount = value(window, cx, "hover-fill", hovered as u8 as f32, HOVER);
                        if amount > 0. {
                            let mut tint = color;
                            tint.a *= amount;
                            window.paint_quad(fill(bounds, tint).corner_radii(px(radius)));
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_spring_carries_position_and_velocity_and_stops() {
        let start = Instant::now();
        let mut tween = Tween::at(0., start);
        tween.to(1., SELECTION, start);
        let turn = start + Duration::from_millis(74);
        let sample = tween.sample(turn);
        assert!(sample.0 > 0. && sample.0 < 1. && sample.1 > 0.);
        tween.to(0., SELECTION, turn);
        assert_eq!(tween.sample(turn), sample);
        let finish = turn + SELECTION.duration();
        assert_eq!(tween.sample(finish), (0., 0.));
        assert!(!tween.running(finish));
    }
}
