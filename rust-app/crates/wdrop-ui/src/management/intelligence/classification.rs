use super::*;
use db::{Plan, Scope};
use wdrop_intelligence::{format_estimated_cost, tracks_usage};

pub(super) enum Prompt {
    Enable,
    Plan(Plan),
    Clear(usize),
}

pub(super) fn sections(form: &Form) -> Vec<AnyElement> {
    let state = &form.m.intelligence;
    let provider = client::selected_provider(false);
    let on = enabled();
    let configured = state.models[0].configured();
    let mut main = vec![form.row(
        "Categorize new items automatically",
        Some(&form.t("wdrop sends the name, type, size, source app and the beginning of the text of new items in the classification scope to the decision model to pick a category. Images and original files aren't sent.")),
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
        main.push(form.row("Status", Some(&status), div()));
    }
    let label = if configured {
        provider.name().to_owned()
    } else {
        form.t("Not configured")
    };
    main.push(form.row(
        "Decision Model",
        Some(&label),
        form.button("configure-decision", "Configure", true, models),
    ));
    let mut scope = Vec::new();
    for (index, (title, key, since)) in db::ZONES.into_iter().enumerate() {
        let included = Platform::preference_bool(key, index != 0);
        let note = (index == 0).then(|| {
            form.t("Copied snippets often lack context, so Clipboard is off by default. Items you pin to the library follow the Library setting.")
        });
        scope.push(form.row(
            title,
            note.as_deref(),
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
    let mut advanced = vec![form.row(
        "Advanced",
        None,
        form.action(
            icon_button(
                "advanced",
                if state.advanced {
                    "chevron.up"
                } else {
                    "chevron.down"
                },
                form.dark,
            ),
            true,
            |m, _| m.intelligence.advanced = !m.intelligence.advanced,
        ),
    )];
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
    let mut history = vec![form.row("Existing Items", feedback, existing)];
    if let Some(Prompt::Plan(plan)) = &state.prompt {
        let detail = form
            .t("%lld items · approximately %lld input tokens. Only enabled areas are included; manual categories are kept. Actual usage may differ.")
            .replacen("%lld", &plan.ids.len().to_string(), 1)
            .replacen("%lld", &plan.estimate.to_string(), 1);
        let (title, label) = if plan.redo {
            ("Recategorize Items?", "Recategorize")
        } else {
            ("Categorize Existing Items?", "Categorize")
        };
        history.push(form.row(
            title,
            Some(&detail),
            controls().child(cancel(form)).child(form.button(
                "confirm-plan",
                label,
                on && !plan.ids.is_empty(),
                enqueue,
            )),
        ));
    }
    let mut sections = vec![
        form.section("", main),
        form.section("Classification Scope", scope),
        form.section("", advanced),
        form.section("", history),
    ];
    if tracks_usage(provider) {
        let mut rows = vec![];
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
        } else {
            rows.push(form.row("Unavailable", None, div()));
        }
        sections.push(form.section("Usage This Month", rows));
    }
    let mut clear = vec![form.row(
        "Automatic categories",
        Some(&form.t("Categories you set yourself are kept. Cleared items aren't categorized again automatically.")),
        form.button("clear-all-auto", "Clear All", true, |m, _| {
            match db::count(&m.database, None) {
                Ok(n) => m.intelligence.prompt = Some(Prompt::Clear(n)),
                Err(_) => m.intelligence.error = Some(Failure::Storage.message(m.chinese)),
            }
        }),
    )];
    if let Some(Prompt::Clear(n)) = state.prompt {
        let title = form
            .t("Clear %lld automatic categories?")
            .replace("%lld", &n.to_string());
        clear.push(form.row(
            &title,
            None,
            controls().child(cancel(form)).child(form.button(
                "confirm-clear",
                "Clear",
                true,
                |m, cx| {
                    invalidate(m);
                    if db::clear(&m.database, None).is_err() {
                        m.intelligence.error = Some(Failure::Storage.message(m.chinese));
                    } else {
                        m.refresh(cx);
                    }
                },
            )),
        ));
    }
    sections.push(form.section("", clear));
    sections
}

fn cancel(form: &Form) -> Stateful<Div> {
    form.button("cancel-ai", "Cancel", true, |m, _| {
        if matches!(
            m.intelligence.prompt,
            Some(Prompt::Plan(Plan { redo: false, .. }))
        ) {
            Platform::set_preference_bool(Pref::CLASSIFICATION_HAS_OFFERED_BACKFILL, true);
        }
        m.intelligence.prompt = None;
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
                    m.intelligence.prompt = Some(Prompt::Plan(plan))
                }
                _ => m.intelligence.feedback = Some(Failure::Storage.message(m.chinese)),
            }
            cx.notify();
        });
    })
    .detach();
}

fn enqueue(m: &mut ManagementWindow, cx: &mut Cx) {
    let Some(Prompt::Plan(plan)) = m.intelligence.prompt.take() else {
        return;
    };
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
