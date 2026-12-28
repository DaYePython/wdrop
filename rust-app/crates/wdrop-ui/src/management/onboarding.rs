use super::*;
use GuidedPermission::{Accessibility, FullDiskAccess};
use wdrop_domain::PreferenceKey as Pref;
use wdrop_platform::{GuideOutcome, GuidedPermission};

#[cfg(all(test, feature = "native-smoke", target_os = "macos"))]
#[gpui::test]
fn onboarding_resumes_until_dismissed_and_skips_permissions_independently(
    cx: &mut gpui::TestAppContext,
) {
    if !intelligence::in_fixture_process() {
        return;
    }
    Platform::isolate_smoke_preferences();
    let finished = || Platform::preference_bool(Pref::HAS_FINISHED_ONBOARDING, false);
    Platform::remove_preference(Pref::HAS_FINISHED_ONBOARDING);
    cx.update(|app| start_services(Path::new("unused"), false, false, app));
    assert!(cx.windows().is_empty() && !finished());
    cx.update(|app| start(false, app));
    assert_eq!(cx.windows().len(), 1);
    assert!(!finished());
    cx.windows()[0]
        .downcast::<Welcome>()
        .unwrap()
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    assert!(!finished());
    cx.update(|app| start(false, app));
    let handle = cx.windows()[0].downcast::<Welcome>().unwrap();
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.simulate_resize(size(px(440.), px(456.)));
    visual.run_until_parked();
    assert!(visual.debug_bounds("welcome-skip").is_some());
    cx.update(|app| guide_returned(Some(handle), GuideOutcome::Cancelled, app));
    assert_eq!(
        handle.read_with(cx, |w, _| w.step).unwrap(),
        Step::Permission(Accessibility)
    );
    cx.update(|app| guide_returned(Some(handle), GuideOutcome::Granted, app));
    visual.run_until_parked();
    assert!(visual.debug_bounds("welcome-shortcut").is_none() && !finished());
    Platform::set_preference_bool(Pref::RESUME_ONBOARDING_AT_TIPS, true);
    cx.update(|app| guide_returned(Some(handle), GuideOutcome::Cancelled, app));
    assert_eq!(
        handle.read_with(cx, |w, _| w.step).unwrap(),
        Step::Permission(FullDiskAccess)
    );
    assert!(!Platform::preference_bool(
        Pref::RESUME_ONBOARDING_AT_TIPS,
        false
    ));
    cx.update(|app| guide_returned(Some(handle), GuideOutcome::Finished, app));
    visual.run_until_parked();
    assert!(visual.debug_bounds("welcome-shortcut").is_some() && !finished());
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    assert!(cx.windows().is_empty() && finished());
    Platform::remove_preference(Pref::HAS_FINISHED_ONBOARDING);
    Platform::set_preference_bool(Pref::RESUME_ONBOARDING_AT_TIPS, true);
    cx.update(|app| start(false, app));
    let handle = cx.windows()[0].downcast::<Welcome>().unwrap();
    assert_eq!(handle.read_with(cx, |w, _| w.step).unwrap(), Step::Tips);
    cx.simulate_keystrokes(handle.into(), "enter");
    cx.run_until_parked();
    assert!(finished() && !Platform::preference_bool(Pref::RESUME_ONBOARDING_AT_TIPS, false));
    Platform::remove_preference(Pref::HAS_FINISHED_ONBOARDING);
    cx.update(|app| start(false, app));
    let mut window = gpui::VisualTestContext::from_window(cx.windows()[0], cx);
    assert!(window.simulate_close());
    assert!(finished());
    window.update(|window, _| window.remove_window());
    Platform::remove_preference(Pref::HAS_FINISHED_ONBOARDING);
    cx.update(|app| start(false, app));
    let handle = cx.windows()[0].downcast::<Welcome>().unwrap();
    cx.simulate_keystrokes(handle.into(), "escape escape");
    cx.run_until_parked();
    assert_eq!(
        handle.read_with(cx, |w, _| (w.step, w.granted)).unwrap(),
        (Step::Tips, false)
    );
    assert!(!finished());
    cx.simulate_keystrokes(handle.into(), "enter");
    cx.run_until_parked();
    assert!(finished());
    cx.update(|app| start(false, app));
    assert!(cx.windows().is_empty());
    Platform::remove_preference(Pref::HAS_FINISHED_ONBOARDING);
    cx.update(|app| start(true, app));
    let handle = cx.windows()[0].downcast::<Welcome>().unwrap();
    assert_eq!(
        handle.read_with(cx, |w, _| w.step).unwrap(),
        Step::Permission(FullDiskAccess)
    );
    Platform::set_preference_bool(Pref::RESUME_ONBOARDING_AT_TIPS, true);
    handle
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    cx.update(|app| start(true, app));
    let handle = cx.windows()[0].downcast::<Welcome>().unwrap();
    assert_eq!(handle.read_with(cx, |w, _| w.step).unwrap(), Step::Tips);
    cx.simulate_keystrokes(handle.into(), "enter");
    cx.run_until_parked();
    assert!(finished() && !Platform::preference_bool(Pref::RESUME_ONBOARDING_AT_TIPS, false));
    Platform::clear_smoke_preferences();
}

type WelcomeHandle = gpui::WindowHandle<Welcome>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    Permission(GuidedPermission),
    Tips,
}

#[cfg(all(feature = "native-smoke", target_os = "macos"))]
pub(super) fn preview_permission(outcome: GuideOutcome, app: &mut App) {
    let welcome = app
        .windows()
        .into_iter()
        .find_map(|w| w.downcast::<Welcome>())
        .unwrap();
    guide_returned(Some(welcome), outcome, app);
}

struct ActiveGuide {
    permission: GuidedPermission,
    welcome: Option<WelcomeHandle>,
    _task: Task<()>,
}
impl Global for ActiveGuide {}

pub(super) fn open_from_privacy(
    permission: GuidedPermission,
    chinese: bool,
    app: &mut App,
) -> bool {
    open_guide(permission, chinese, None, app)
}

fn open_guide(
    permission: GuidedPermission,
    chinese: bool,
    welcome: Option<WelcomeHandle>,
    app: &mut App,
) -> bool {
    if app
        .try_global::<ActiveGuide>()
        .is_some_and(|guide| guide.permission != permission)
    {
        let previous = app.remove_global::<ActiveGuide>().welcome;
        guide_returned(previous, GuideOutcome::Cancelled, app);
    }
    if !permission.open_settings() {
        return false;
    }
    if welcome.is_some() && permission == FullDiskAccess {
        // System Settings can relaunch the app before the card's callback fires.
        Platform::set_preference_bool(Pref::RESUME_ONBOARDING_AT_TIPS, true);
        Platform::sync_preferences();
    }
    if app.has_global::<ActiveGuide>() {
        let active = app.global_mut::<ActiveGuide>();
        active.welcome = active.welcome.or(welcome);
        return true;
    }
    let (title, detail) = if GuidedPermission::uses_app_picker() {
        (
            permission.title(),
            "Select wdrop from the list, then follow the prompts.",
        )
    } else {
        (
            "Drag wdrop into the list above",
            "If it's listed, turn on its switch.",
        )
    };
    let close = if permission == FullDiskAccess {
        "Done"
    } else {
        "Close"
    };
    let labels = [title, detail, close, "Automatic paste is on"]
        .map(|key| localized(key, chinese, false).to_owned());
    let task = app.spawn(async move |cx| {
        let outcome =
            Platform::permission_guide(permission, labels, cx.background_executor().clone()).await;
        let _ = cx.update(|app| {
            let guide = app.remove_global::<ActiveGuide>();
            guide_returned(guide.welcome, outcome, app);
        });
    });
    app.set_global(ActiveGuide {
        permission,
        welcome,
        _task: task,
    });
    true
}

fn guide_returned(welcome: Option<WelcomeHandle>, outcome: GuideOutcome, app: &mut App) {
    if let Some(handle) = welcome {
        let _ = handle.update(app, |welcome, _window, cx| {
            if outcome == GuideOutcome::Cancelled {
                Platform::remove_preference(Pref::RESUME_ONBOARDING_AT_TIPS);
            } else {
                if outcome == GuideOutcome::Granted {
                    welcome.granted = true;
                }
                welcome.advance();
            }
            welcome.error = None;
            #[cfg(not(test))]
            Platform::present_manager(_window);
            cx.notify();
        });
    }
    app.refresh_windows();
}

struct Welcome {
    focus: FocusHandle,
    chinese: bool,
    step: Step,
    granted: bool,
    recording: bool,
    error: Option<String>,
}

fn finish() {
    Platform::set_preference_bool(Pref::HAS_FINISHED_ONBOARDING, true);
    Platform::remove_preference(Pref::RESUME_ONBOARDING_AT_TIPS);
}

pub(super) fn is_open(app: &App) -> bool {
    app.windows()
        .iter()
        .any(|w| w.downcast::<Welcome>().is_some())
}

pub(super) fn focus_if_open(app: &mut App) -> bool {
    let Some(handle) = app
        .windows()
        .into_iter()
        .find_map(|w| w.downcast::<Welcome>())
    else {
        return false;
    };
    let _ = handle.update(app, |_, window, _| {
        #[cfg(not(test))]
        Platform::present_welcome(window);
        #[cfg(test)]
        window.activate_window();
    });
    true
}

pub(super) fn start(trusted: bool, app: &mut App) {
    if Platform::preference_bool(Pref::HAS_FINISHED_ONBOARDING, false) {
        return;
    }
    let resume = Platform::preference_bool(Pref::RESUME_ONBOARDING_AT_TIPS, false);
    if is_open(app) {
        return;
    }
    let chinese = Platform::prefers_simplified_chinese();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(size(px(440.), px(488.)), app)),
        is_resizable: false,
        is_minimizable: false,
        titlebar: Some(gpui::TitlebarOptions {
            title: Some(
                localized("Welcome to wdrop", chinese, false)
                    .to_owned()
                    .into(),
            ),
            appears_transparent: true,
            ..Default::default()
        }),
        focus: false,
        show: false,
        ..Default::default()
    };
    if let Err(error) = app.open_window(options, move |window, cx| {
        #[cfg(not(test))]
        Platform::present_welcome(window);
        window.on_window_should_close(cx, |_, _| {
            finish();
            true
        });
        cx.new(|cx| {
            let focus = cx.focus_handle();
            window.focus(&focus);
            cx.observe_window_activation(window, |this: &mut Welcome, window, cx| {
                this.recording = false;
                if window.is_window_active() {
                    this.granted = Platform::accessibility_is_trusted();
                }
                cx.notify();
            })
            .detach();
            #[cfg(not(test))]
            cx.on_release(|_, cx| {
                if !cx
                    .windows()
                    .iter()
                    .any(|w| w.downcast::<ManagementWindow>().is_some())
                {
                    Platform::dismiss_manager()
                }
            })
            .detach();
            Welcome {
                focus,
                chinese,
                step: if resume {
                    Step::Tips
                } else if trusted {
                    Step::Permission(FullDiskAccess)
                } else {
                    Step::Permission(Accessibility)
                },
                granted: trusted,
                recording: false,
                error: None,
            }
        })
    }) {
        eprintln!("Could not open welcome window: {error}");
    }
}

impl Welcome {
    fn close(window: &mut Window) {
        finish();
        window.remove_window();
    }
    fn advance(&mut self) {
        self.error = None;
        self.step = match self.step {
            Step::Permission(Accessibility) => Step::Permission(FullDiskAccess),
            _ => Step::Tips,
        };
    }
    fn proceed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Step::Permission(permission) = self.step else {
            return Self::close(window);
        };
        if open_guide(
            permission,
            self.chinese,
            window.window_handle().downcast::<Welcome>(),
            cx,
        ) {
            Platform::hide_welcome(window);
        } else {
            self.error = Some(self.t("Couldn't change this setting. Try again."));
            cx.notify();
        }
    }
    fn t(&self, key: &str) -> String {
        localized(key, self.chinese, false).to_owned()
    }
}
impl Render for Welcome {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let progress =
            crate::motion::changed(window, cx, "onboarding", (self.step, self.granted), false);
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let text = |s: &str| {
            div()
                .text_color(secondary_text_color(dark))
                .child(self.t(s))
        };
        let mut body = div()
            .opacity(progress)
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(if self.error.is_some() { 8. } else { 14. }))
            .px(px(36.))
            .pt(px(72.))
            .pb(px(24.))
            .text_size(px(13.))
            .text_color(primary_text_color(dark))
            .bg(rgb(if dark { 0x242426 } else { 0xffffff }))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if this.recording {
                    this.recording = false;
                    if key.key != "escape" {
                        let shortcut =
                            (!matches!(key.key.as_str(), "delete" | "backspace")).then_some(key);
                        this.error = ManagementWindow::change_shortcut(0, shortcut, cx)
                            .err()
                            .map(|message| this.t(&message));
                    }
                    cx.notify();
                } else {
                    match key.key.as_str() {
                        "escape" if this.step != Step::Tips => {
                            this.advance();
                            cx.notify();
                        }
                        "escape" => Self::close(window),
                        "enter" => this.proceed(window, cx),
                        "w" if key.modifiers.platform => Self::close(window),
                        _ => return,
                    }
                }
                cx.stop_propagation();
            }));
        let card = || {
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(9.))
                .p(px(12.))
                .rounded(px(12.))
                .bg(rgba(0x88888819))
        };
        let title = |s: &str| {
            div()
                .text_size(px(17.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(self.t(s))
        };
        let mut buttons = div().w_full().flex().justify_between().items_center();
        if self.step == Step::Tips {
            let mut tips = div().w_full().flex().gap(px(10.));
            for (icon, label, detail) in [
                (
                    "magnifyingglass",
                    "Type to search",
                    if self.granted {
                        "Open the Sheet, start typing, then press Return to paste."
                    } else {
                        "Open the Sheet, start typing, then press Return to copy."
                    },
                ),
                (
                    "cursorarrow.motionlines",
                    "Shake to drop",
                    "Shake the mouse while dragging files to stash or pin them.",
                ),
            ] {
                tips = tips.child(
                    card()
                        .flex_1()
                        .min_w_0()
                        .child(symbol(icon, 0x0a84ff, 20.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(self.t(label)))
                        .child(text(detail).text_size(px(12.))),
                );
            }
            let label = ManagementWindow::shortcut_labels(cx)[0].clone();
            let label = match (self.recording, self.chinese) {
                (true, true) => "请按快捷键…".into(),
                (true, false) => "Press keys…".into(),
                (false, _) if !label.is_empty() => label,
                (_, true) => "录制快捷键".into(),
                _ => "Record Shortcut".into(),
            };
            body = body
                .child(if self.granted {
                    symbol("checkmark.circle.fill", 0x34c759, 52.)
                } else {
                    symbol("hand.wave.fill", 0x0a84ff, 52.)
                })
                .child(title(if self.granted {
                    "Automatic paste is on"
                } else {
                    "Welcome to wdrop"
                }))
                .child(text("Here are the two quickest ways to use wdrop."))
                .child(tips)
                .child(
                    card()
                        .flex_row()
                        .justify_between()
                        .items_center()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(symbol("menubar.dock.rectangle", 0x0a84ff, 16.))
                                .child(self.t("Open Sheet")),
                        )
                        .child(settings::button("welcome-shortcut", label, dark).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.recording = true;
                                this.error = None;
                                window.focus(&this.focus);
                                cx.notify();
                            }),
                        )),
                );
            buttons = buttons.child(div());
        } else {
            let disk = self.step == Step::Permission(FullDiskAccess);
            let picker = GuidedPermission::uses_app_picker();
            let mut steps = card().p(px(14.)).gap(px(12.)).line_height(px(16.));
            for (i, key) in [
                "Open System Settings",
                if picker {
                    "Select wdrop from the list"
                } else {
                    "Drag wdrop into the list"
                },
                if picker {
                    "Choose what to allow in System Settings"
                } else if disk {
                    "Confirm access and reopen wdrop if asked"
                } else {
                    "Confirm with Touch ID or your password"
                },
            ]
            .into_iter()
            .enumerate()
            {
                steps = steps.child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .child(
                            div()
                                .text_color(rgb(0x0a84ff))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child((i + 1).to_string()),
                        )
                        .child(self.t(key)),
                );
            }
            let (heading, description, note) = if disk {
                (
                    FullDiskAccess.title(),
                    GuidedPermission::DISK_DESCRIPTION,
                    "Full access includes private data like mail and messages. You can skip this and change it later.",
                )
            } else {
                (
                    "Turn On Automatic Paste",
                    "Press Return to paste straight into the current app.",
                    "If you skip this, Return only copies.",
                )
            };
            body = body
                .child(
                    div()
                        .size(px(84.))
                        .flex_shrink_0()
                        .p(px(8.))
                        .child(crate::management_settings::icons::product_icon().size_full()),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.))
                        .child(title(heading))
                        .child(text(description).text_center().line_height(px(17.))),
                )
                .child(steps)
                .child(div().flex_1())
                .child(
                    text(note)
                        .text_center()
                        .text_size(px(12.))
                        .line_height(px(16.)),
                );
            buttons = buttons.child(
                settings::button("welcome-skip", self.t("Not Now"), dark)
                    .min_h(px(28.))
                    .px(px(14.))
                    .rounded_full()
                    .text_size(px(13.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.advance();
                        cx.notify();
                    })),
            );
        }
        body.when_some(self.error.clone(), |el, e| {
            el.child(div().text_color(rgb(0xe54842)).child(e))
        })
        .when(self.step == Step::Tips, |el| el.child(div().flex_1()))
        .child(
            buttons.child(
                settings::button(
                    "welcome-next",
                    self.t(if self.step == Step::Tips {
                        "Done"
                    } else {
                        "Open System Settings"
                    }),
                    dark,
                )
                .min_h(px(28.))
                .px(px(14.))
                .rounded_full()
                .text_size(px(13.))
                .bg(rgb(0x007aff))
                .text_color(rgb(0xffffff))
                .on_click(cx.listener(|this, _, window, cx| this.proceed(window, cx))),
            ),
        )
    }
}
