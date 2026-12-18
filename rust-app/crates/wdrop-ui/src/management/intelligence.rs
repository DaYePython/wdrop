use super::{
    ManagementWindow, SettingsPage,
    settings::{button, choice_button, icon_button, row, section, switch},
};
use gpui::{AnyElement, App, Context, Div, ElementId, Stateful, div, prelude::*, px};
use std::path::{Path, PathBuf};
use wdrop_domain::PreferenceKey as Pref;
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
mod suggestions;

use catalog::Catalog;
use classification::Prompt;
use client::{Failure, Provider, Settings};
use suggestions::Suggestions;

type Cx<'a> = Context<'a, ManagementWindow>;

#[derive(Default)]
pub(crate) struct Intelligence {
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
    pub(super) fn apply(&mut self, database: &Path, writable: bool, cx: &mut Cx) {
        if writable {
            client::migrate();
        }
        *self = Self {
            revision: self.revision + 1,
            models: [false, true]
                .map(|general| models::Model::load(Provider::selected(general), writable)),
            catalog: Catalog::load(),
            usage: db::usage(database).ok(),
            ..Self::default()
        };
        cx.notify();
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

pub(crate) fn selectable_categories() -> Vec<String> {
    Catalog::load().selectable()
}

pub(super) fn add_category_matches(query: &mut wdrop_persistence::ItemQuery) {
    if query.query.trim().is_empty() {
        return;
    }
    let catalog = Catalog::load();
    for term in query.query.split_whitespace() {
        let needle = term.to_lowercase();
        for (key, name) in catalog
            .renamed
            .iter()
            .chain(catalog.custom.iter().map(|c| (&c.key, &c.name)))
        {
            if name.to_lowercase().contains(&needle) {
                let keys = query.category_keys.entry(term.into()).or_default();
                if !keys.contains(key) {
                    keys.push(key.clone());
                }
            }
        }
    }
}

pub(crate) fn service(database: PathBuf, cx: &mut App) {
    client::migrate();
    queue::start(database, cx);
}

fn enabled() -> bool {
    Platform::preference_bool(Pref::CLASSIFICATION_ENABLED, false)
        && Platform::preference_bool(Pref::CLASSIFICATION_HAS_SHOWN_DISCLOSURE, false)
        && Platform::preference_double(Pref::CLASSIFICATION_ENABLED_SINCE, 0.) > 0.
}

fn threshold() -> f64 {
    Platform::preference_double(Pref::CLASSIFICATION_THRESHOLD, 0.6).clamp(0., 1.)
}
fn excerpt_length() -> usize {
    Platform::preference_integer(Pref::CLASSIFICATION_EXCERPT_LENGTH, 4000).clamp(0, 4000) as usize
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
