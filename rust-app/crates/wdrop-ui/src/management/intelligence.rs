use super::{
    ManagementWindow, SettingsPage,
    settings::{button, choice_button, icon_button, row, section, switch},
};
use crate::management_settings::controls;
use crate::text_input::{TextChanged, TextInput};
use gpui::{AnyElement, App, Context, Div, ElementId, Stateful, div, prelude::*, px};
use std::path::{Path, PathBuf};
use uuid::Uuid;
use wdrop_domain::PreferenceKey as Pref;
use wdrop_intelligence::{clamp_excerpt_length, clamp_threshold, is_classification_enabled};
use wdrop_platform::Platform;

mod catalog;
mod categories;
mod classification;
mod client;
mod credentials;
#[cfg(all(test, feature = "native-smoke", target_os = "macos"))]
pub(super) use credentials::in_fixture_process;
mod db;
mod models;
mod queue;
mod recognition;
pub(crate) use recognition::{recognition_unavailable, retry_recognition};
mod suggestions;

use catalog::Catalog;
pub(crate) use catalog::CatalogExt;
pub(super) use classification::Plan;
use classification::Prompt;
use client::{Failure, Provider, Settings};
use suggestions::Suggestions;

type Cx<'a> = Context<'a, ManagementWindow>;

#[derive(Default)]
pub(crate) struct Intelligence {
    writable: bool,
    models: [models::Model; 2],
    catalog: Catalog,
    advanced: bool,
    redirect: Option<(SettingsPage, SettingsPage, &'static str)>,
    prompt: Option<Prompt>,
    pending_delete: Option<(String, usize)>,
    suggestions: Suggestions,
    preparing: bool,
    feedback: Option<String>,
    error: Option<String>,
    usage: Option<(i64, i64, i64)>,
    revision: u64,
}

impl Intelligence {
    pub(super) fn leave_categories(&mut self) {
        self.suggestions = Suggestions::default();
        self.pending_delete = None;
    }

    pub(super) fn apply(&mut self, database: &Path, writable: bool, cx: &mut Cx) {
        if writable {
            client::migrate();
        }
        *self = Self {
            writable,
            revision: self.revision + 1,
            models: [false, true]
                .map(|general| models::Model::load(client::selected_provider(general), writable)),
            catalog: Catalog::load(),
            usage: db::usage(database).ok(),
            ..Self::default()
        };
        self.attach_model_inputs(cx);
        cx.notify();
    }

    fn attach_model_inputs(&mut self, cx: &mut Cx) {
        for index in 0..self.models.len() {
            let Some(settings) = self.models[index].settings.as_ref() else {
                continue;
            };
            let model = settings.model().to_owned();
            let url = settings.raw_url().to_owned();
            let model_input = cx.new(|cx| {
                let mut input = TextInput::with_placeholder(
                    cx,
                    settings.provider().default_model().into(),
                    false,
                );
                input.set_text(&model, cx);
                input
            });
            let url_input = cx.new(|cx| {
                let mut input = TextInput::with_placeholder(
                    cx,
                    settings.provider().default_url().into(),
                    false,
                );
                input.set_text(&url, cx);
                input
            });
            let key_input =
                cx.new(|cx| TextInput::with_placeholder(cx, "Paste your API key".into(), true));
            for entity in [&model_input, &url_input, &key_input] {
                cx.subscribe(entity, |_, _, _: &TextChanged, cx| cx.notify())
                    .detach();
            }
            self.models[index].model_input = Some(model_input);
            self.models[index].url_input = Some(url_input);
            self.models[index].key_input = Some(key_input);
            self.models[index].editing_key = false;
        }
    }

    pub(super) fn commit_model_drafts(&mut self, cx: &mut Cx) {
        let drafts = self
            .models
            .iter()
            .filter_map(|model| {
                let settings = model.settings.as_ref()?;
                Some((
                    settings.provider(),
                    model
                        .model_input
                        .as_ref()
                        .map(|input| input.read(cx).text().to_owned())
                        .unwrap_or_else(|| settings.raw_model().to_owned()),
                    model
                        .url_input
                        .as_ref()
                        .map(|input| input.read(cx).text().to_owned())
                        .unwrap_or_else(|| settings.raw_url().to_owned()),
                ))
            })
            .collect::<Vec<_>>();
        let mut changed = false;
        for (provider, model, url) in drafts {
            let settings = Settings::load(provider);
            if settings.raw_model() != model || settings.raw_url() != url {
                Platform::set_preference_fields(provider.fields(), model.trim(), url.trim());
                Platform::set_preference_bool(Pref::CLASSIFICATION_KEY_VERIFIED, false);
                queue::invalidate();
                changed = true;
            }
        }
        if changed {
            self.changed();
            self.models = [false, true].map(|general| {
                models::Model::load(client::selected_provider(general), self.writable)
            });
            self.attach_model_inputs(cx);
        }
    }

    fn changed(&mut self) {
        self.revision += 1;
        self.suggestions = Suggestions::default();
        self.prompt = None;
        self.preparing = false;
        self.feedback = None;
        self.error = None;
    }
}

pub(crate) fn category_name(key: &str, chinese: bool) -> String {
    Catalog::load().name(key, chinese)
}

pub(super) fn delete_category(m: &mut ManagementWindow, key: String, cx: &mut Cx) {
    categories::delete_key(m, key, cx);
}

pub(super) fn enqueue_classification(m: &mut ManagementWindow, plan: Plan, cx: &mut Cx) {
    classification::enqueue_plan(m, plan, cx);
}

pub(super) fn clear_automatic_categories(m: &mut ManagementWindow, cx: &mut Cx) {
    classification::clear_automatic_categories(m, cx);
}

pub(crate) fn selectable_categories() -> Vec<String> {
    Catalog::load().selectable()
}

pub(crate) fn add_category_matches(query: &mut wdrop_persistence::ItemQuery) {
    if query.query.trim().is_empty() {
        return;
    }
    query.category_keys = Catalog::load().category_keys_for_query(&query.query);
}

pub(crate) fn is_enabled() -> bool {
    enabled()
}

pub(crate) struct SelectionPlan {
    ids: Vec<Uuid>,
    epoch: i64,
    pub has_manual: bool,
    pub has_others: bool,
}

impl SelectionPlan {
    pub fn prepare(
        database: &Path,
        ids: &[Uuid],
        epoch: i64,
    ) -> Result<Self, wdrop_persistence::PersistenceError> {
        let scope = db::Scope::load();
        let store = db::open(database, false)?;
        let candidates = store.selection_candidates(ids, &scope.0)?;
        Ok(Self {
            epoch,
            has_manual: candidates.iter().any(|(_, manual)| *manual),
            has_others: candidates.iter().any(|(_, manual)| !*manual),
            ids: candidates.into_iter().map(|(id, _)| id).collect(),
        })
    }

    pub fn current(&self) -> bool {
        enabled() && self.epoch == db::epoch()
    }
}

pub(crate) use db::epoch as classification_epoch;

pub(crate) fn recategorize_selection(
    database: &Path,
    plan: &SelectionPlan,
    include_manual: bool,
) -> Result<usize, wdrop_persistence::PersistenceError> {
    let scope = db::Scope::load();
    let mut store = db::open(database, true)?;
    let queued = store.enqueue_selection_if_current(&plan.ids, &scope.0, include_manual, || {
        plan.current() && scope.current()
    })?;
    if queued > 0 {
        queue::wake();
    }
    Ok(queued)
}

pub(crate) fn service(database: PathBuf, cx: &mut App) {
    client::migrate();
    recognition::start(database.clone(), cx);
    queue::start(database, cx);
}

fn enabled() -> bool {
    is_classification_enabled(
        Platform::preference_bool(Pref::CLASSIFICATION_ENABLED, false),
        Platform::preference_bool(Pref::CLASSIFICATION_HAS_SHOWN_DISCLOSURE, false),
        Platform::preference_double(Pref::CLASSIFICATION_ENABLED_SINCE, 0.),
    )
}

fn threshold() -> f64 {
    clamp_threshold(Platform::preference_double(
        Pref::CLASSIFICATION_THRESHOLD,
        0.6,
    ))
}

fn excerpt_length() -> usize {
    clamp_excerpt_length(Platform::preference_integer(
        Pref::CLASSIFICATION_EXCERPT_LENGTH,
        4000,
    ))
}

fn redirect(
    manager: &mut ManagementWindow,
    from: SettingsPage,
    to: SettingsPage,
    message: &'static str,
    cx: &mut Cx,
) {
    manager.settings_page(to, cx);
    manager.intelligence.redirect = Some((from, to, message));
}

fn controls() -> Div {
    div().flex().items_center().gap(px(6.)).flex_shrink_0()
}

struct Form<'a, 'b> {
    m: &'a ManagementWindow,
    dark: bool,
    cx: &'a Context<'b, ManagementWindow>,
}

impl Form<'_, '_> {
    fn t(&self, key: &str) -> String {
        self.m.t(key)
    }
    fn section(&self, key: &str, rows: Vec<AnyElement>) -> AnyElement {
        section(&self.t(key), rows, self.dark)
    }

    fn section_with(
        &self,
        key: &str,
        rows: Vec<AnyElement>,
        accessory: Option<AnyElement>,
        footer: Option<AnyElement>,
    ) -> AnyElement {
        controls::group(&self.t(key), rows, accessory, footer, self.dark)
    }

    fn icon_row(
        &self,
        icon: &'static str,
        title: &str,
        description: Option<&str>,
        control: impl IntoElement,
    ) -> AnyElement {
        controls::icon_row(icon, &self.t(title), description, control, self.dark)
    }

    fn footer(&self, text: impl Into<String>) -> AnyElement {
        div().child(text.into()).into_any_element()
    }

    fn badge(&self, title: impl Into<String>, icon: &'static str, color: gpui::Rgba) -> Div {
        controls::status_badge(title, icon, color, self.dark)
    }
    fn row(&self, key: &str, detail: Option<&str>, control: impl IntoElement) -> AnyElement {
        row(&self.t(key), detail, control, self.dark)
    }

    fn action(
        &self,
        control: Stateful<Div>,
        active: bool,
        click: impl Fn(&mut ManagementWindow, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        if !self.m.writable || !active {
            return control.opacity(0.45).cursor_default();
        }
        crate::management_settings::controls::focusable(control, self.dark).on_click(
            self.cx.listener(move |m, _, _, cx| {
                if m.writable {
                    m.intelligence.error = None;
                    click(m, cx);
                    cx.notify();
                }
            }),
        )
    }

    fn choice(
        &self,
        id: impl Into<ElementId>,
        label: String,
        selected: bool,
        click: impl Fn(&mut ManagementWindow, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        self.action(
            choice_button(id, label, selected, self.dark),
            !selected,
            click,
        )
    }

    fn button(
        &self,
        id: impl Into<ElementId>,
        label: &str,
        active: bool,
        click: impl Fn(&mut ManagementWindow, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        self.action(button(id, self.t(label), self.dark), active, click)
    }
}

pub(super) fn sections(
    manager: &ManagementWindow,
    page: SettingsPage,
    dark: bool,
    cx: &mut Context<ManagementWindow>,
) -> Vec<AnyElement> {
    let form = Form {
        m: manager,
        dark,
        cx,
    };
    let mut sections = Vec::new();
    if let Some(error) = &manager.intelligence.error {
        let close = form.button("dismiss-ai-error", "Close", true, |m, _| {
            m.intelligence.error = None
        });
        sections.push(form.section("Status", vec![row(error, None, close, dark)]));
    }
    if let Some((from, to, message)) = manager.intelligence.redirect
        && to == page
    {
        let label = manager
            .t("Back to %@")
            .replace("%@", &from.title(manager.chinese));
        let actions = controls()
            .child(form.button("ai-back", &label, true, move |m, cx| {
                m.intelligence.redirect = None;
                m.settings_page(from, cx);
            }))
            .child(
                form.action(icon_button("ai-close", "xmark", dark), true, |m, _| {
                    m.intelligence.redirect = None
                }),
            );
        sections.push(form.section("AI", vec![form.row(message, None, actions)]));
    }
    match page {
        SettingsPage::Classification => sections.extend(classification::sections(&form)),
        SettingsPage::Categories => sections.extend(categories::sections(&form)),
        SettingsPage::Models => sections.extend([0, 1].map(|index| models::section(&form, index))),
        _ => {}
    }
    sections
}
