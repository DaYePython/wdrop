use super::super::{Confirmation, ConfirmationAction};
use super::*;
pub(crate) use db::Plan;
use db::Scope;
use wdrop_intelligence::{format_estimated_cost, tracks_usage};

pub(super) enum Prompt {
    Enable,
}

pub(super) fn sections(form: &Form) -> Vec<AnyElement> {
    let state = &form.m.intelligence;
    let provider = client::selected_provider(false);
    let on = enabled();
    let configured = state.models[0].configured();
    let mut main = vec![form.icon_row(
        "sparkles",
        "Categorize new items automatically",
        None,
        form.action(switch("smart-enable", on), true, toggle),
    )];
    if let Some(Prompt::Enable) = state.prompt {
        let mut detail = form
            .t("wdrop will send the name, type, size, source app and up to %lld characters of text of new items in the classification scope to %@ over HTTPS to pick a category. By default, clipboard items are sent only after you pin them to the library. Images, original files and sensitive clipboard content are never sent. You can turn this off at any time.")
            .replace("%lld", &excerpt_length().to_string())
            .replace("%@", provider.name());
        if state.models[0].uses_local_http() {
            detail = detail.replace("HTTPS", "HTTP");
            detail.push_str(models::local_gateway_notice(form.m.chinese));
        }
        main.push(form.row(
            "Turn On Smart Categories?",
            Some(&detail),
            controls().child(cancel(form)).child(form.button(
                "confirm-enable",
                "Turn On",
                configured,
                enable,
            )),
        ));
    }
    if on {
        let status = if state.models[0].needs_model() {
            form.t("Choose a model first.")
        } else if !configured {
            form.t("Not set up: add an API key")
        } else if Platform::preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, false) {
            form.t("API key is invalid")
        } else {
            form.t(queue::status(form.cx))
        };
        main.push(form.icon_row(
            "dot.radiowaves.left.and.right",
            "Status",
            None,
            form.badge(&status, status_icon(&status), status_color(&status)),
        ));
    }
    let label = if configured {
        provider.name().to_owned()
    } else {
        form.t("Not configured")
    };
    main.push(form.icon_row(
        "cpu",
        "Decision Model",
        Some(&label),
        form.button("configure-decision", "Configure", true, models),
    ));

    let main_footer = form.footer(form.t(
        "wdrop sends the name, type, size, source app and the beginning of the text of new items in the classification scope to the decision model to pick a category. Images and original files aren't sent.",
    ));

    let mut scope = Vec::new();
    for (index, (title, key, since)) in db::ZONES.into_iter().enumerate() {
        let included = Platform::preference_bool(key, index != 0);
        scope.push(form.icon_row(
            match index {
                0 => "doc.on.clipboard",
                1 => "tray",
                _ => "archivebox",
            },
            title,
            None,
            form.action(switch(key, included), true, move |m, cx| {
                if included {
                    disable(m, key, Some(&title.to_ascii_lowercase()), cx);
                } else {
                    Platform::set_preference_double(since, now());
                    Platform::set_preference_bool(key, true);
                    invalidate(m);
                }
            }),
        ));
    }
    let scope_footer = form.footer(form.t(
        "Copied snippets often lack context, so Clipboard is off by default. Items you pin to the library follow the Library setting.",
    ));

    let advanced_toggle = form.action(
        div()
            .id("advanced")
            .debug_selector(|| "advanced".into())
            .w_full()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(crate::tinted_symbol(
                if state.advanced {
                    "chevron.down"
                } else {
                    "chevron.right"
                },
                crate::secondary_text_color(form.dark),
                10.,
            ))
            .child(form.t("Advanced")),
        true,
        |m, _| m.intelligence.advanced = !m.intelligence.advanced,
    );
    let mut advanced = vec![advanced_toggle.into_any_element()];
    if state.advanced {
        let mut cutoffs = controls();
        for percent in [50, 60, 70, 80] {
            let value = percent as f64 / 100.;
            let chosen = threshold() == value;
            cutoffs = cutoffs.child(form.choice(
                ("cutoff", percent as usize),
                format!("{percent}%"),
                chosen,
                move |m, _| {
                    Platform::set_preference_double(Pref::CLASSIFICATION_THRESHOLD, value);
                    m.intelligence.changed();
                    queue::invalidate();
                },
            ));
        }
        advanced.push(form.row("Minimum Confidence", None, cutoffs));
        let mut lengths = controls();
        for length in [1000, 2000, 4000] {
            let chosen = excerpt_length() == length;
            lengths = lengths.child(form.choice(
                ("length", length),
                length.to_string(),
                chosen,
                move |m, _| {
                    Platform::set_preference_integer(
                        Pref::CLASSIFICATION_EXCERPT_LENGTH,
                        length as i64,
                    );
                    m.intelligence.changed();
                    queue::invalidate();
                },
            ));
        }
        advanced.push(
            form.row(
                "Text Sent per Item",
                Some(
                    &form
                        .t("Up to %lld characters")
                        .replace("%lld", &excerpt_length().to_string()),
                ),
                lengths,
            ),
        );
    }

    let mut existing = controls();
    for (redo, label) in [(false, "Categorize"), (true, "Recategorize")] {
        existing = existing.child(form.button(
            label,
            label,
            on && configured && !state.preparing,
            move |m, cx| prepare(m, redo, false, cx),
        ));
    }
    let progress = form.t("Working");
    let feedback = if state.preparing {
        Some(progress.as_str())
    } else {
        state.feedback.as_deref()
    };
    let history = vec![form.icon_row("square.stack.3d.up", "Existing Items", feedback, existing)];

    let mut sections = vec![
        form.section_with("", main, None, Some(main_footer)),
        form.section_with("Classification Scope", scope, None, Some(scope_footer)),
        form.section("", advanced),
        form.section("", history),
    ];
    if tracks_usage(provider) {
        let mut rows = vec![];
        let mut footer = None;
        if let Some((requests, tokens, missing)) = state.usage {
            let cost_text = format_estimated_cost(tokens);
            let rate = format_estimated_cost(1_000_000);
            let price = form
                .t("Counted from the usage %@ reports, at %@ per million input tokens. Your bill from the service is final.")
                .replace("%1$@", provider.name())
                .replace("%2$@", &rate)
                .replacen("%@", provider.name(), 1)
                .replacen("%@", &rate, 1);
            let omitted = (missing > 0).then(|| {
                form.t("%lld requests didn't report usage and aren't included.")
                    .replace("%lld", &missing.to_string())
            });
            rows.push(form.row("Requests", None, requests.to_string()));
            rows.push(form.row("Input Tokens", omitted.as_deref(), tokens.to_string()));
            rows.push(form.row("Estimated Cost", Some(&price), cost_text));
            footer = omitted.map(|text| form.footer(text));
        } else {
            rows.push(form.row("Unavailable", None, div()));
        }
        sections.push(form.section_with("Usage This Month", rows, None, footer));
    }
    let clear =
        vec![form.icon_row(
            "tag.slash",
            "Automatic categories",
            None,
            form.button("clear-all-auto", "Clear All", true, |m, _| match db::count(
                &m.database,
                None,
            ) {
                Ok(count) => {
                    m.confirmation = Some(Confirmation {
                        title: m
                            .t("Clear %lld automatic categories?")
                            .replace("%lld", &count.to_string()),
                        message: m.t("You can't undo this."),
                        confirm_title: m.t("Clear"),
                        action: ConfirmationAction::ClearAutomaticCategories,
                    });
                }
                Err(_) => m.intelligence.error = Some(Failure::Storage.message(m.chinese)),
            }),
        )];
    sections.push(form.section_with(
        "",
        clear,
        None,
        Some(form.footer(form.t(
            "Categories you set yourself are kept. Cleared items aren't categorized again automatically.",
        ))),
    ));
    sections
}

fn status_icon(status: &str) -> &'static str {
    match status {
        "Working" => "checkmark.circle.fill",
        "API key is invalid" => "exclamationmark.triangle.fill",
        "Choose a model first." | "Not set up: add an API key" => "key.fill",
        "Too many requests, retrying later" => "clock.fill",
        "Network unavailable, will continue when online" => "wifi.slash",
        _ => "exclamationmark.triangle.fill",
    }
}

fn status_color(status: &str) -> gpui::Rgba {
    match status {
        "Working" => gpui::rgb(0x34c759),
        "API key is invalid" => gpui::rgb(0xff3b30),
        "Choose a model first." | "Not set up: add an API key" => gpui::rgb(0xff9f0a),
        "Too many requests, retrying later" | "Network unavailable, will continue when online" => {
            gpui::rgb(0xff9f0a)
        }
        _ => gpui::rgb(0xff9f0a),
    }
}

/*
    The remaining classification actions keep their existing queue and scope
    semantics. They are intentionally below the render description so the
    state transitions stay isolated from the Swift-shaped layout.
*/

fn cancel(form: &Form) -> Stateful<Div> {
    form.button("cancel-ai", "Cancel", true, |m, _| {
        m.intelligence.prompt = None
    })
}

fn models(m: &mut ManagementWindow, cx: &mut Cx) {
    redirect(
        m,
        SettingsPage::Classification,
        SettingsPage::Models,
        "Configure a decision model before turning on Smart Categories.",
        cx,
    );
}

fn toggle(m: &mut ManagementWindow, cx: &mut Cx) {
    if enabled() {
        disable(m, Pref::CLASSIFICATION_ENABLED, None, cx);
    } else if !m.intelligence.models[0].configured() {
        models(m, cx);
    } else if !Platform::preference_bool(Pref::CLASSIFICATION_HAS_SHOWN_DISCLOSURE, false) {
        m.intelligence.prompt = Some(Prompt::Enable);
    } else {
        enable(m, cx);
    }
}

fn now() -> f64 {
    chrono::Utc::now().timestamp_millis() as f64 / 1000.
}

fn enable(m: &mut ManagementWindow, cx: &mut Cx) {
    Platform::set_preference_bool(Pref::CLASSIFICATION_HAS_SHOWN_DISCLOSURE, true);
    Platform::set_preference_double(Pref::CLASSIFICATION_ENABLED_SINCE, now());
    Platform::set_preference_bool(Pref::CLASSIFICATION_ENABLED, true);
    invalidate(m);
    if !Platform::preference_bool(Pref::CLASSIFICATION_HAS_OFFERED_BACKFILL, false) {
        prepare(m, false, true, cx);
    }
}

fn invalidate(m: &mut ManagementWindow) {
    Platform::set_preference_integer(
        Pref::CLASSIFICATION_REQUEST_EPOCH,
        db::epoch().wrapping_add(1),
    );
    queue::invalidate();
    m.intelligence.changed();
}

fn disable(m: &mut ManagementWindow, key: &str, zone: Option<&str>, _cx: &mut Cx) {
    Platform::set_preference_bool(key, false);
    invalidate(m);
    if db::open(&m.database, true)
        .and_then(|db| db::cancel(&db, zone))
        .is_err()
    {
        m.intelligence.error = Some(Failure::Storage.message(m.chinese));
    }
}

fn prepare(m: &mut ManagementWindow, redo: bool, first: bool, cx: &mut Cx) {
    if !enabled() || m.intelligence.preparing {
        return;
    }
    m.intelligence.preparing = true;
    m.intelligence.prompt = None;
    m.intelligence.feedback = None;
    let revision = m.intelligence.revision;
    let path = m.database.clone();
    let scope = Scope::load();
    cx.spawn(async move |weak, cx| {
        let result = cx
            .background_spawn(async move { db::plan(&path, scope, redo) })
            .await;
        let _ = weak.update(cx, |m, cx| {
            if m.intelligence.revision != revision || !m.writable {
                return;
            }
            m.intelligence.preparing = false;
            match result {
                Ok(plan) if first && plan.ids.is_empty() => {
                    Platform::set_preference_bool(Pref::CLASSIFICATION_HAS_OFFERED_BACKFILL, true)
                }
                Ok(plan) if plan.scope.current() => {
                    let (title, confirm_title) = if plan.redo {
                        ("Recategorize Items?", "Recategorize")
                    } else {
                        ("Categorize Existing Items?", "Categorize")
                    };
                    let detail = m
                        .t("%lld items · approximately %lld input tokens. Only enabled areas are included; manual categories are kept. Actual usage may differ.")
                        .replacen("%lld", &plan.ids.len().to_string(), 1)
                        .replacen("%lld", &plan.estimate.to_string(), 1);
                    m.confirmation = Some(Confirmation {
                        title: m.t(title),
                        message: detail,
                        confirm_title: m.t(confirm_title),
                        action: ConfirmationAction::ClassificationPlan(plan),
                    });
                }
                _ => m.intelligence.feedback = Some(Failure::Storage.message(m.chinese)),
            }
            cx.notify();
        });
    })
    .detach();
}

pub(super) fn enqueue_plan(m: &mut ManagementWindow, plan: Plan, cx: &mut Cx) {
    if !plan.redo {
        Platform::set_preference_bool(Pref::CLASSIFICATION_HAS_OFFERED_BACKFILL, true);
    }
    let revision = m.intelligence.revision;
    let path = m.database.clone();
    m.intelligence.preparing = true;
    cx.spawn(async move |weak, cx| {
        let result = cx
            .background_spawn(async move { db::enqueue(&path, &plan) })
            .await;
        let _ = weak.update(cx, |m, cx| {
            if m.intelligence.revision != revision {
                return;
            }
            m.intelligence.preparing = false;
            m.intelligence.feedback = Some(match result {
                Ok(n) => m.t("Queued %lld items").replace("%lld", &n.to_string()),
                Err(_) => Failure::Storage.message(m.chinese),
            });
            cx.notify();
        });
    })
    .detach();
}

pub(super) fn clear_automatic_categories(m: &mut ManagementWindow, cx: &mut Cx) {
    invalidate(m);
    if db::clear(&m.database, None).is_err() {
        m.intelligence.error = Some(Failure::Storage.message(m.chinese));
    } else {
        m.refresh(cx);
    }
}
