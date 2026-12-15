use super::*;
use wdrop_domain::PreferenceKey as Pref;

#[cfg(all(test, feature = "native-smoke"))]
#[gpui::test]
fn onboarding_resumes_until_dismissed_and_skips_trusted_launch(cx: &mut gpui::TestAppContext) {
    if !intelligence::in_fixture_process() {
        return;
    }
    Mac::isolate_smoke_preferences();
    let finished = || Mac::preference_bool(Pref::HAS_FINISHED_ONBOARDING, false);
    Mac::remove_preference(Pref::HAS_FINISHED_ONBOARDING);
    cx.update(|app| start_services(Path::new("unused"), false, app));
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
    cx.update(|app| guide_returned(Some(handle), false, app));
    visual.run_until_parked();
    assert!(visual.debug_bounds("welcome-shortcut").is_none() && !finished());
    cx.update(|app| guide_returned(Some(handle), true, app));
    visual.run_until_parked();
    assert!(visual.debug_bounds("welcome-shortcut").is_some() && !finished());
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    assert!(cx.windows().is_empty() && finished());
    Mac::remove_preference(Pref::HAS_FINISHED_ONBOARDING);
    cx.update(|app| start(false, app));
    let mut window = gpui::VisualTestContext::from_window(cx.windows()[0], cx);
    assert!(window.simulate_close());
    assert!(finished());
    window.update(|window, _| window.remove_window());
    Mac::remove_preference(Pref::HAS_FINISHED_ONBOARDING);
    cx.update(|app| start(false, app));
    cx.simulate_keystrokes(cx.windows()[0], "escape");
    cx.run_until_parked();
    assert!(finished());
    cx.update(|app| start(false, app));
    assert!(cx.windows().is_empty());
    Mac::remove_preference(Pref::HAS_FINISHED_ONBOARDING);
    cx.update(|app| start(true, app));
    assert!(finished() && cx.windows().is_empty());
    Mac::remove_preference(Pref::HAS_FINISHED_ONBOARDING);
}

type WelcomeHandle = gpui::WindowHandle<Welcome>;

struct ActiveGuide(Option<WelcomeHandle>);
impl Global for ActiveGuide {}

pub(super) fn open_from_privacy(chinese: bool, app: &mut App) -> bool {
    open_guide(chinese, None, app)
}

fn open_guide(chinese: bool, welcome: Option<WelcomeHandle>, app: &mut App) -> bool {
    if !Mac::open_accessibility_settings() {
        return false;
    }
    if app.has_global::<ActiveGuide>() {
        if welcome.is_some() {
            app.global_mut::<ActiveGuide>().0 = welcome;
        }
        return true;
    }
    app.set_global(ActiveGuide(welcome));
    let labels = [
        "Drag wdrop into the list above",
        "If it's listed, turn on its switch.",
        "Close",
        "Automatic paste is on",
    ]
    .map(|key| localized(key, chinese, false).to_owned());
    app.spawn(async move |cx| {
        let granted = Mac::accessibility_guide(labels, cx.background_executor().clone()).await;
        let _ = cx.update(|app| {
            let guide = app.remove_global::<ActiveGuide>();
            guide_returned(guide.0, granted, app);
        });
    })
    .detach();
    true
}

fn guide_returned(welcome: Option<WelcomeHandle>, granted: bool, app: &mut App) {
    if let Some(handle) = welcome {
        let _ = handle.update(app, |welcome, _window, cx| {
            welcome.granted = granted;
            welcome.error = None;
            #[cfg(not(test))]
            Mac::present_manager(_window);
            cx.notify();
        });
    }
    app.refresh_windows();
}

struct Welcome {
    focus: FocusHandle,
    chinese: bool,
    granted: bool,
    recording: bool,
    error: Option<String>,
}

fn finish() {
    Mac::set_preference_bool(Pref::HAS_FINISHED_ONBOARDING, true);
}

pub(super) fn is_open(app: &App) -> bool {
    app.windows()
        .iter()
        .any(|w| w.downcast::<Welcome>().is_some())
}

pub(super) fn start(trusted: bool, app: &mut App) {
    if Mac::preference_bool(Pref::HAS_FINISHED_ONBOARDING, false) {
        return;
    }
    if trusted {
        finish();
        return;
    }
    if is_open(app) {
        return;
    }
    let chinese = Mac::prefers_simplified_chinese();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(size(px(440.), px(456.)), app)),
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
        Mac::present_manager(window);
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
                    this.granted = Mac::accessibility_is_trusted();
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
                    Mac::dismiss_manager()
                }
            })
            .detach();
            Welcome {
                focus,
                chinese,
                granted: false,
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
    fn proceed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.granted {
            Self::close(window);
        } else if open_guide(
            self.chinese,
            window.window_handle().downcast::<Welcome>(),
            cx,
        ) {
            Mac::hide_welcome(window);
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
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(14.))
            .px(px(36.))
            .pt(px(40.))
            .pb(px(24.))
            .text_size(px(13.))
            .text_color(primary_text_color(dark))
            .bg(rgb(if dark { 0x242426 } else { 0xf5f5f7 }))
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
                .text_size(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(self.t(s))
        };
        let mut buttons = div().w_full().flex().justify_between().items_center();
        if self.granted {
            let mut tips = div().w_full().flex().gap(px(10.));
            for (label, detail) in [
                (
                    "Type to search",
                    "Open the Sheet, start typing, then press Return to paste.",
                ),
                (
                    "Shake to drop",
                    "Shake the mouse while dragging files to stash or pin them.",
                ),
            ] {
                tips = tips.child(
                    card()
                        .flex_1()
                        .min_w_0()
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
                .child(symbol("checkmark.circle.fill", 0x34c759, 52.))
                .child(title("Automatic paste is on"))
                .child(text("Here are the two quickest ways to use wdrop."))
                .child(tips)
                .child(
                    card()
                        .flex_row()
                        .justify_between()
                        .items_center()
                        .child(self.t("Open Sheet"))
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
            let mut steps = card();
            for (i, key) in [
                "Open System Settings",
                "Drag wdrop into the list",
                "Confirm with Touch ID or your password",
            ]
            .into_iter()
            .enumerate()
            {
                steps = steps.child(format!("{}   {}", i + 1, self.t(key)));
            }
            body = body
                .child(crate::management_settings::icons::product_icon().size(px(84.)))
                .child(title("Turn On Automatic Paste"))
                .child(text("Press Return to paste straight into the current app.").text_center())
                .child(steps)
                .child(text("If you skip this, Return only copies.").text_size(px(12.)));
            buttons = buttons.child(
                settings::button("welcome-skip", self.t("Not Now"), dark)
                    .on_click(|_, window, _| Self::close(window)),
            );
        }
        body.when_some(self.error.clone(), |el, e| {
            el.child(div().text_color(rgb(0xe54842)).child(e))
        })
        .child(div().flex_1())
        .child(
            buttons.child(
                settings::button(
                    "welcome-next",
                    self.t(if self.granted {
                        "Done"
                    } else {
                        "Open System Settings"
                    }),
                    dark,
                )
                .bg(rgb(0x007aff))
                .text_color(rgb(0xffffff))
                .on_click(cx.listener(|this, _, window, cx| this.proceed(window, cx))),
            ),
        )
    }
}
