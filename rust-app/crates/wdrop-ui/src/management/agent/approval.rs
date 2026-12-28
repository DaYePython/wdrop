use super::bridge;
use crate::motion::{self, Feedback};
use crate::theme::{card_border_color, card_fill_color, primary_text_color, secondary_text_color};
use gpui::{
    App, Context, FocusHandle, IntoElement, ParentElement, Render, Styled, Window,
    WindowAppearance, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div,
    prelude::*, px, size,
};
use std::time::Duration;
use wdrop_agent::{ApprovalCard, ApprovalScope};

const WINDOW_HEIGHT: f32 = 340.;

fn exclusion_summary(apps: usize, collections: usize, chinese: bool) -> String {
    if apps == 0 && collections == 0 {
        return crate::localized("No app or collection exclusions", chinese, false).to_owned();
    }
    if chinese {
        return match (apps, collections) {
            (0, _) => format!("已排除 {collections} 个集合"),
            (_, 0) => format!("已排除 {apps} 个 App"),
            _ => format!("已排除 {apps} 个 App 和 {collections} 个集合"),
        };
    }
    let mut parts = Vec::new();
    for (count, kind) in [(apps, "app"), (collections, "collection")] {
        if count > 0 {
            let suffix = if count == 1 { "" } else { "s" };
            parts.push(format!("{count} {kind}{suffix}"));
        }
    }
    format!("Excluding {}", parts.join(" and "))
}

pub(super) struct AgentApproval {
    card: ApprovalCard,
    dismissal: Option<gpui::Task<()>>,
    chinese: bool,
    focus: FocusHandle,
}

impl AgentApproval {
    fn new(card: ApprovalCard, chinese: bool, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                if weak.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            card,
            dismissal: None,
            chinese,
            focus,
        }
    }

    fn scope_summary(&self) -> String {
        let scope = &self.card.scope;
        let mut areas = Vec::new();
        if scope.reads_shelf {
            areas.push(self.label("Shelf"));
        }
        if scope.reads_library {
            areas.push(self.label("Library"));
        }
        if scope.reads_clipboard {
            areas.push(format!(
                "{} ({})",
                self.label("Clipboard"),
                self.clipboard_range(scope)
            ));
        }
        let read = if areas.is_empty() {
            self.label("Can read: None")
        } else {
            let separator = if self.chinese { "、" } else { ", " };
            self.label("Can read: %@")
                .replace("%@", &areas.join(separator))
        };
        let write = if scope.may_write {
            self.label("Can add and organize items")
        } else {
            self.label("Read-only (cannot add or edit)")
        };
        let exclusions = exclusion_summary(
            scope.excluded_apps.len(),
            scope.excluded_collections.len(),
            self.chinese,
        );
        format!(
            "{read}\n{write}\n{exclusions}\n{}",
            self.label("Sensitive items stay private")
        )
    }

    fn clipboard_range(&self, scope: &ApprovalScope) -> String {
        match scope.clipboard_hours {
            0 => self.label("All History"),
            1 => self.label("1 Hour"),
            168 => self.label("7 Days"),
            _ => self.label("24 Hours"),
        }
    }

    fn label(&self, key: &str) -> String {
        crate::localized(key, self.chinese, false).to_owned()
    }
}

impl Render for AgentApproval {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let text = primary_text_color(dark);
        let secondary = secondary_text_color(dark);
        let remaining =
            (self.card.deadline - chrono::Utc::now().timestamp_millis() as f64 / 1000.0).max(0.0);
        let countdown = self
            .label("Times out in %llds")
            .replace("%lld", &remaining.ceil().to_string());
        let card_id = self.card.id;
        let entering = motion::changed(window, cx, "approval", card_id, true);
        let closing = self.dismissal.is_some();
        let exit = motion::value(
            window,
            cx,
            "approval-exit",
            closing as u8 as f32,
            motion::HOVER,
        );
        let visible = entering * (1. - exit);
        let tick = motion::PROGRESS.duration().as_secs_f64();
        let fraction = ((remaining / tick).floor() * tick / 30.).min(1.) as f32;
        let fraction = motion::value(window, cx, card_id, fraction, motion::PROGRESS);
        let verified = self.card.record.signing_identifier.is_some();
        let identity = self
            .card
            .record
            .signing_identifier
            .as_deref()
            .or(self.card.record.executable_path.as_deref())
            .unwrap_or(&self.card.record.client_key)
            .to_owned();
        let title = self
            .label("%@ wants to access wdrop")
            .replace("%@", &self.card.record.display_name);
        let button = |id: &'static str, label: String, primary: bool| {
            div()
                .id(gpui::ElementId::Name(format!("{id}-{card_id}").into()))
                .px(px(12.))
                .py(px(6.))
                .rounded(px(7.))
                .cursor_pointer()
                .feedback(gpui::rgba(0x88888828), 7.)
                .text_size(px(12.))
                .text_color(if primary {
                    gpui::rgba(0xffffffff)
                } else {
                    text
                })
                .bg(if primary {
                    gpui::rgb(0x0a84ff)
                } else {
                    card_border_color(dark)
                })
                .child(label)
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .track_focus(&self.focus)
            .child(
                div()
                    .w(px(400.))
                    .opacity(visible)
                    .relative()
                    .top(px(motion::distance((1. - visible) * 10.)))
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .rounded(px(20.))
                    .bg(card_fill_color(dark))
                    .border_1()
                    .border_color(card_border_color(dark))
                    .text_color(text)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .line_clamp(2)
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .child(title),
                            )
                            .when(!verified, |element| {
                                element.child(
                                    div()
                                        .px(px(6.))
                                        .py(px(2.))
                                        .rounded(px(9.))
                                        .bg(gpui::rgba(0xff9f0a33))
                                        .text_color(gpui::rgb(0xff9f0a))
                                        .text_size(px(11.))
                                        .child(self.label("Unverified")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(secondary)
                            .line_clamp(2)
                            .child(identity),
                    )
                    .child(
                        div()
                            .p(px(9.))
                            .rounded(px(8.))
                            .bg(gpui::rgba(0x8080801a))
                            .text_size(px(11.))
                            .text_color(secondary)
                            .child(self.scope_summary()),
                    )
                    .when(self.card.expanded_notice, |element| {
                        element.child(
                            div()
                                .text_size(px(11.))
                                .text_color(gpui::rgb(0xff9f0a))
                                .child(
                                    self.label(
                                        "Permissions expanded. Review and click Allow again.",
                                    ),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(secondary)
                                    .child(countdown),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(px(8.))
                                    .child(
                                        button("agent-deny", self.label("Deny"), false).on_click(
                                            cx.listener(move |_, _, _, cx| {
                                                bridge::submit_approval(cx, card_id, false)
                                            }),
                                        ),
                                    )
                                    .child(
                                        button(
                                            "agent-allow",
                                            if self.card.session_only {
                                                self.label("Allow for This Session")
                                            } else {
                                                self.label("Allow")
                                            },
                                            true,
                                        )
                                        .on_click(
                                            cx.listener(move |_, _, _, cx| {
                                                bridge::submit_approval(cx, card_id, true)
                                            }),
                                        ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .h(px(3.))
                            .w(gpui::relative(fraction))
                            .bg(gpui::rgb(if verified { 0x0a84ff } else { 0xff9f0a })),
                    ),
            )
            .when(closing, |root| {
                root.child(div().absolute().inset_0().occlude())
            })
    }
}

pub(super) fn present(cx: &mut App, card: ApprovalCard) {
    if let Some(handle) = cx
        .windows()
        .into_iter()
        .find_map(|window| window.downcast::<AgentApproval>())
    {
        let _ = handle.update(cx, |view, _, cx| {
            view.dismissal = None;
            view.card = card;
            cx.notify();
        });
        return;
    }
    let size = size(px(440.), px(WINDOW_HEIGHT));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(size, cx)),
        titlebar: None,
        kind: WindowKind::PopUp,
        focus: false,
        show: true,
        is_movable: false,
        is_resizable: false,
        window_background: WindowBackgroundAppearance::Blurred,
        ..Default::default()
    };
    let chinese = wdrop_platform::Platform::prefers_simplified_chinese();
    if let Ok(handle) = cx.open_window(options, move |window, cx| {
        let _ = wdrop_platform::Platform::show_sheet(window, WINDOW_HEIGHT);
        cx.new(|cx| AgentApproval::new(card, chinese, cx))
    }) {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
    }
}

pub(super) fn dismiss(cx: &mut App) {
    for handle in cx
        .windows()
        .into_iter()
        .filter_map(|window| window.downcast::<AgentApproval>())
    {
        let _ = handle.update(cx, |view, window, cx| {
            if view.dismissal.is_some() {
                return;
            }
            let card = view.card.id;
            view.dismissal = Some(cx.spawn_in(window, async move |weak, cx| {
                cx.background_executor()
                    .timer(motion::HOVER.duration())
                    .await;
                let _ = weak.update_in(cx, |view, window, _| {
                    if view.card.id == card && view.dismissal.is_some() {
                        window.remove_window();
                    }
                });
            }));
            cx.notify();
        });
    }
}

#[test]
fn approval_exclusions_show_both_counts() {
    assert_eq!(exclusion_summary(1, 2, true), "已排除 1 个 App 和 2 个集合");
    assert_eq!(exclusion_summary(0, 1, true), "已排除 1 个集合");
    assert_eq!(
        exclusion_summary(1, 2, false),
        "Excluding 1 app and 2 collections"
    );
}
