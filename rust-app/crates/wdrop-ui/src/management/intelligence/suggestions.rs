use super::*;
use std::sync::Arc;
use wdrop_intelligence::{SuggestedCategory, SuggestionTrial};

#[derive(Default)]
pub(super) struct Suggestions {
    confirming: bool,
    task: Option<gpui::Task<()>>,
    lifetime: Arc<()>,
    scope: Option<db::Scope>,
    revision: u64,
    interrupted: Option<SuggestionTrial>,
    testing: bool,
    candidates: Vec<SuggestedCategory>,
    message: Option<String>,
}

fn missing(m: &ManagementWindow) -> Option<(SettingsPage, &'static str, &'static str)> {
    if !m.intelligence.models[1].configured() {
        Some((
            SettingsPage::Models,
            "Configure a general model before using Suggest Categories.",
            "Suggesting categories needs a general model. Click the button to set it up.",
        ))
    } else if !m.intelligence.models[0].configured()
        || Platform::preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, false)
    {
        Some((
            SettingsPage::Models,
            "Configure a decision model before using Suggest Categories.",
            "Suggesting categories needs a decision model. Click the button to set it up.",
        ))
    } else if !enabled() {
        Some((
            SettingsPage::Classification,
            "Turn on Smart Categories before using Suggest Categories.",
            "Suggesting categories needs Smart Categories turned on. Click the button to turn it on.",
        ))
    } else {
        None
    }
}

pub(super) fn section(form: &Form) -> AnyElement {
    let state = &form.m.intelligence.suggestions;
    let running = state.task.is_some();
    let hint = if running {
        form.t(if state.testing {
            "Trying the suggestions on your items"
        } else {
            "Asking the general model"
        })
    } else if let Some(message) = &state.message {
        message.clone()
    } else if !state.candidates.is_empty() {
        form.t("Each suggestion was tried on your items. Nothing changes until you add it.")
    } else if let Some((_, _, message)) = missing(form.m) {
        form.t(message)
    } else {
        form.t("Looks through items in Other or Uncategorized. Nothing changes until you add a suggestion.")
    };
    let action = form.button(
        "suggest-categories",
        if running {
            "Cancel"
        } else {
            "Suggest Categories"
        },
        !state.confirming,
        |m, cx| {
            if m.intelligence.suggestions.task.is_some() {
                m.intelligence.suggestions = Suggestions::default();
            } else if let Some((page, message, _)) = missing(m) {
                redirect(m, SettingsPage::Categories, page, message, cx);
            } else {
                m.intelligence.suggestions = Suggestions {
                    confirming: true,
                    ..Default::default()
                };
            }
        },
    );
    let mut rows = vec![form.icon_row("wand.and.stars", "Find New Categories", None, action)];
    if let Some(trial) = &state.interrupted {
        let done = trial.completed_count();
        let total = trial.item_count();
        let (title, detail) = if form.m.chinese {
            (
                "继续试算",
                format!("已处理 {done}/{total} 条。只重新请求未完成的条目。"),
            )
        } else {
            (
                "Resume trial",
                format!("Processed {done}/{total}. Only unfinished items will be requested."),
            )
        };
        let actions = controls()
            .child(form.button("discard-trial", "Cancel", true, |manager, _| {
                manager.intelligence.suggestions = Suggestions::default();
            }))
            .child(form.button("resume-trial", title, true, confirm));
        rows.push(row(title, Some(&detail), actions, form.dark));
    }
    if state.confirming {
        let general = client::selected_provider(true).name();
        let decision = client::selected_provider(false).name();
        let mut detail = form
            .t("wdrop will send the name, type, source app and up to %lld characters of text of up to %lld items in Other or Uncategorized to %@, then try the suggestions with %@. Images, original files, sensitive content and items from ignored apps aren't sent.")
            .replace("%1$lld", "300")
            .replace("%2$lld", "60")
            .replace("%3$@", general)
            .replace("%4$@", decision)
            .replacen("%lld", "300", 1)
            .replace("%lld", "60")
            .replacen("%@", general, 1)
            .replace("%@", decision);
        if form
            .m
            .intelligence
            .models
            .iter()
            .any(models::Model::uses_local_http)
        {
            detail.push_str(models::local_gateway_notice(form.m.chinese));
        }
        let actions = controls()
            .child(form.button("cancel-suggestions", "Cancel", true, |m, _| {
                m.intelligence.suggestions.confirming = false
            }))
            .child(form.button("confirm-suggestions", "Suggest Categories", true, confirm));
        rows.push(form.row("Suggest Categories?", Some(&detail), actions));
    }
    for (index, candidate) in state.candidates.iter().enumerate() {
        let detail = format!(
            "{} · {} · {}",
            candidate.proposal.description,
            form.t("Would hold %lld items")
                .replace("%lld", &candidate.matched_ids.len().to_string()),
            candidate.examples.join(" · ")
        );
        rows.push(row(
            &candidate.proposal.name,
            Some(&detail),
            form.action(
                crate::management_settings::controls::checkbox(
                    ("suggested", index),
                    candidate.selected,
                    form.dark,
                ),
                true,
                move |m, _| {
                    if let Some(item) = m.intelligence.suggestions.candidates.get_mut(index) {
                        item.selected = !item.selected;
                    }
                },
            ),
            form.dark,
        ));
    }
    if !state.candidates.is_empty() {
        let selected = state.candidates.iter().any(|c| c.selected);
        rows.push(form.row(
            "Your Categories",
            None,
            form.button("add-suggested", "Add Selected", selected, accept),
        ));
    }
    form.section_with("AI Suggestions", rows, None, Some(form.footer(hint)))
}

fn confirm(m: &mut ManagementWindow, cx: &mut Cx) {
    let state = &m.intelligence.suggestions;
    if !m.writable || state.task.is_some() || (!state.confirming && state.interrupted.is_none()) {
        return;
    }
    m.intelligence.suggestions.confirming = false;
    if let Some((page, message, _)) = missing(m) {
        redirect(m, SettingsPage::Categories, page, message, cx);
        return;
    }
    let general_settings = Settings::load(client::selected_provider(true));
    let decision_settings = Settings::load(client::selected_provider(false));
    let scope = db::Scope::load();
    let path = m.database.clone();
    let catalog = m.intelligence.catalog.clone();
    let language = if m.chinese { "zh-Hans" } else { "en" };
    let cutoff = threshold();
    let state = &mut m.intelligence.suggestions;
    let resume = state.interrupted.take();
    if resume.is_some()
        && (state.scope.as_ref() != Some(&scope) || state.revision != queue::revision())
    {
        *state = scope_changed(m.chinese);
        return;
    }
    state.testing = resume.is_some();
    state.revision = queue::revision();
    let revision = state.revision;
    state.message = None;
    state.scope = Some(scope.clone());
    let lifetime = Arc::downgrade(&state.lifetime);
    let generation = lifetime.clone();
    state.task = Some(cx.spawn(async move |weak, cx| {
        let mut interrupted = None;
        let result = async {
            let active = move || {
                lifetime.upgrade().is_some()
                    && queue::revision() == revision
                    && !Platform::preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, false)
            };
            let generating = active.clone();
            let scope_for_propose = scope.clone();
            let path_for_propose = path.clone();
            let mut trial = if let Some(trial) = resume {
                trial
            } else {
                let proposal = cx.background_spawn(async move {
                    let general = general_settings.connect()?;
                    let decisions = decision_settings.connect()?;
                    SuggestionTrial::propose(
                        &path_for_propose,
                        &scope_for_propose.0,
                        catalog,
                        language,
                        &general,
                        decisions,
                        cutoff,
                        || generating() && scope_for_propose.current(),
                    )
                }).await?;
                let Some(trial) = proposal else {
                    return Ok((Vec::new(), 0));
                };
                trial
            };
            let _ = weak.update(cx, |m, cx| {
                if generation.strong_count() == 0 {
                    return;
                }
                m.intelligence.suggestions.testing = true;
                cx.notify();
            });
            let visible = weak
                .read_with(cx, |m, _| {
                    m.writable
                        && matches!(
                            m.section,
                            super::super::Section::Settings(SettingsPage::Categories)
                        )
                })
                .unwrap_or(false);
            if !visible || !active() {
                return Err(Failure::Cancelled);
            }
            let scope_for_eval = scope.clone();
            let (trial, outcome) = cx
                .background_spawn(async move {
                    let outcome = trial.evaluate_all(|| active() && scope_for_eval.current());
                    (trial, outcome)
                })
                .await;
            if !scope.current() || queue::revision() != revision {
                return Err(Failure::Cancelled);
            }
            if let Err(error) = &outcome
                && (error.retryable_or_ambiguous() || *error == Failure::Offline)
            {
                interrupted = Some(trial);
            }
            outcome
        }
        .await;
        let _ = weak.update(cx, |m, cx| {
            if generation.strong_count() == 0 {
                return;
            }
            m.intelligence.usage = db::usage(&m.database).ok();
            let mut state = Suggestions { revision, ..Suggestions::default() };
            match result {
                Ok((items, rejected)) if items.is_empty() => {
                    state.message = Some(if rejected > 0 {
                        m.t("%lld suggestions didn't fit your items well enough, so none are shown.")
                            .replace("%lld", &rejected.to_string())
                    } else {
                        m.t("Your items don't have much in common yet. No new categories are needed.")
                    });
                }
                Ok((items, _)) => {
                    state.scope = m.intelligence.suggestions.scope.take();
                    state.candidates = items;
                }
                Err(Failure::Cancelled) => (),
                Err(error) => {
                    state.message = Some(error.message(m.chinese));
                    state.interrupted = interrupted;
                    state.scope = m.intelligence.suggestions.scope.take();
                }
            }
            m.intelligence.suggestions = state;
            cx.notify();
        });
    }));
}

fn scope_changed(chinese: bool) -> Suggestions {
    Suggestions {
        message: Some(if chinese {
            "分类设置已变更，请重新生成建议。".into()
        } else {
            "Classification settings changed. Generate suggestions again.".into()
        }),
        ..Default::default()
    }
}

fn accept(m: &mut ManagementWindow, cx: &mut Cx) {
    if missing(m).is_some() {
        return;
    }
    let Some(scope) = m.intelligence.suggestions.scope.clone().filter(|scope| {
        scope.current() && m.intelligence.suggestions.revision == queue::revision()
    }) else {
        m.intelligence.suggestions = scope_changed(m.chinese);
        return;
    };
    let mut added = 0;
    let mut ids = Vec::new();
    for candidate in m
        .intelligence
        .suggestions
        .candidates
        .iter()
        .filter(|c| c.selected)
    {
        let p = &candidate.proposal;
        if m.intelligence
            .catalog
            .add(&p.name, &p.description, &p.english_name)
            .is_some()
        {
            added += 1;
            ids.extend(candidate.matched_ids.iter().cloned());
        }
    }
    if added == 0 {
        return;
    }
    categories::commit(m, cx);
    let plan = db::Plan {
        ids,
        estimate: 0,
        redo: true,
        scope,
    };
    m.intelligence.suggestions.message = Some(match db::enqueue(&m.database, &plan) {
        Ok(queued) => m
            .t("Added %lld categories. Queued %lld items.")
            .replace("%1$lld", &added.to_string())
            .replace("%2$lld", &queued.to_string())
            .replacen("%lld", &added.to_string(), 1)
            .replacen("%lld", &queued.to_string(), 1),
        Err(_) => Failure::Storage.message(m.chinese),
    });
}
