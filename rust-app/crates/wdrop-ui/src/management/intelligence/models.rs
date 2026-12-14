use super::*;

#[derive(Default)]
pub(super) struct Model {
    settings: Option<Settings>,
    masked: Option<String>,
    reusable: bool,
    models: Vec<String>,
    expanded: bool,
    request: Option<uuid::Uuid>,
    result: Option<Result<String, Failure>>,
}

impl Model {
    pub fn load(provider: Provider, writable: bool) -> Self {
        let settings = Settings::load(provider);
        let mut model = Self::default();
        if writable {
            match provider.key() {
                Ok(Some(key)) => {
                    let n = key.chars().count();
                    let suffix: String = key.chars().skip(if n > 4 { n - 4 } else { n }).collect();
                    model.masked = Some(format!("{}{suffix}", "•".repeat(n.min(4))));
                }
                Err(error) => model.result = Some(Err(error)),
                Ok(None) => {
                    model.reusable = provider == Provider::Chat
                        && settings.url() == provider.default_url()
                        && matches!(Provider::Decisions.key(), Ok(Some(_)))
                }
            }
        }
        model.settings = Some(settings);
        model
    }

    pub fn configured(&self) -> bool {
        self.masked.is_some()
            && self
                .settings
                .as_ref()
                .is_some_and(|s| !s.model().is_empty() && s.valid())
    }
}

pub(super) fn section(form: &Form, index: usize) -> AnyElement {
    let model = &form.m.intelligence.models[index];
    let Some(settings) = &model.settings else {
        return form.section("Models", vec![]);
    };
    let provider = settings.provider;
    let is_general = provider.general();
    let title = if is_general {
        "General Model"
    } else {
        "Decision Model"
    };
    let options = if is_general {
        [Provider::Anthropic, Provider::Chat]
    } else {
        [Provider::Jev, Provider::Decisions]
    };
    let mut services = controls();
    for option in options {
        let label = if option == provider {
            format!("✓ {}", option.name())
        } else {
            option.name().into()
        };
        services = services.child(form.button(
            option.account(),
            &label,
            provider != option,
            move |m, _| {
                option.select();
                changed(m, option);
            },
        ));
    }
    let mut rows = vec![form.row("Service", None, services)];
    let mut address = settings.url().to_owned();
    match provider {
        Provider::Decisions => address.push_str(&format!("\n{}",form.t("For Azure OpenAI, enter https://<resource>.openai.azure.com/openai/v1."))),
        Provider::Chat => address.push_str(&format!("\n{}",form.t("Works with services compatible with OpenAI Chat Completions. Enter their server address."))),
        _ => {}
    }
    rows.push(form.row(
        "Server Address",
        Some(&address),
        form.button(("server", index), "Edit", true, move |m, cx| {
            edit(m, index, Field::Url, cx)
        }),
    ));
    let saved = model.masked.is_some();
    let mut keys = controls().child(form.button(
        ("api-key", index),
        if saved {
            "Change"
        } else {
            "Paste your API key"
        },
        true,
        move |m, cx| edit(m, index, Field::Key, cx),
    ));
    if saved {
        keys = keys.child(
            form.button(("remove-key", index), "Remove", true, move |m, _| {
                store(m, provider, None)
            }),
        );
    }
    rows.push(form.row("API Key", model.masked.as_deref(), keys));
    if model.reusable {
        rows.push(form.row(
            "OpenAI",
            None,
            form.button(
                "reuse-key",
                "Use the OpenAI Key from the Decision Model",
                true,
                |m, _| {
                    if Settings::load(Provider::Chat).url() != Provider::Chat.default_url() {
                        return;
                    }
                    match Provider::Decisions.key() {
                        Ok(Some(key)) => store(m, Provider::Chat, Some(&key)),
                        _ => m.intelligence.models[1].result = Some(Err(Failure::Keychain)),
                    }
                },
            ),
        ));
    }
    let mut model_actions = controls().child(form.button(
        ("edit-model", index),
        "Edit",
        true,
        move |m, cx| edit(m, index, Field::Model, cx),
    ));
    if !model.models.is_empty() {
        model_actions = model_actions.child(form.button(
            ("choose", index),
            if model.expanded { "Close" } else { "Choose" },
            true,
            move |m, _| {
                let state = &mut m.intelligence.models[index];
                state.expanded = !state.expanded;
            },
        ));
    }
    let load = if model.models.is_empty() {
        "Load Models"
    } else {
        "Reload Models"
    };
    let ready = saved && model.request.is_none();
    model_actions = model_actions.child(form.button(
        ("load-models", index),
        load,
        ready,
        move |m, cx| request(m, index, true, cx),
    ));
    let name = if settings.model().is_empty() {
        form.t("Choose a model first.")
    } else {
        settings.model().into()
    };
    rows.push(form.row("Model", Some(&name), model_actions));
    if model.expanded {
        let mut list = div()
            .id(("available-models", index))
            .max_h(px(190.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(4.))
            .py(px(6.));
        for (i, name) in model.models.iter().enumerate() {
            let name = name.clone();
            let value = name.clone();
            let label = if settings.model() == name {
                format!("✓ {name}")
            } else {
                name
            };
            let id = if is_general {
                "general-model"
            } else {
                "decision-model"
            };
            list = list.child(form.action(
                button((id, i), label, form.dark).flex_shrink_0(),
                true,
                move |m, _| {
                    commit(m, provider, Field::Model, &value);
                },
            ));
        }
        rows.push(list.into_any_element());
    }
    let mut actions = controls();
    if !is_general && settings.url() == provider.default_url() {
        let console = if provider == Provider::Jev {
            "https://console.typesafe.ai"
        } else {
            "https://platform.openai.com"
        };
        actions = actions.child(
            form.button("ai-console", "Open Console", true, move |_, cx| {
                cx.open_url(console)
            }),
        );
    }
    actions = actions.child(form.button(
        ("test-model", index),
        "Test Connection",
        ready,
        move |m, cx| request(m, index, false, cx),
    ));
    let status = match &model.result {
        Some(Ok(text)) => text.clone(),
        Some(Err(err)) => err.message(form.m.chinese),
        None if model.request.is_some() => form.t("Working"),
        None if !is_general
            && saved
            && Mac::preference_bool(Pref::CLASSIFICATION_KEY_VERIFIED, false) =>
        {
            form.t("API key verified")
        }
        None => form.t("Status"),
    };
    let info = if is_general {
        "Suggest Categories uses it to propose new categories. Nothing is sent until you start it in Category List and confirm."
    } else {
        "Smart Categories uses it to pick a category from the list. It only returns decisions and can't write text."
    };
    rows.push(row(&status, Some(&form.t(info)), actions, form.dark));
    form.section(title, rows)
}

#[derive(Clone, Copy)]
enum Field {
    Key,
    Model,
    Url,
}

fn edit(m: &ManagementWindow, index: usize, field: Field, cx: &mut Cx) {
    let Some(settings) = m.intelligence.models[index].settings.clone() else {
        return;
    };
    let (title, initial) = match field {
        Field::Key => (m.t("API Key"), String::new()),
        Field::Model => (
            format!("{} · {}", m.t("Model"), settings.provider.default_model()),
            settings.model.clone(),
        ),
        Field::Url => (
            format!(
                "{} · {}",
                m.t("Server Address"),
                settings.provider.default_url()
            ),
            settings.url.clone(),
        ),
    };
    let chinese = m.chinese;
    cx.spawn(async move |weak, cx| {
        let Some(value) =
            Mac::prompt_text(&title, &initial, matches!(field, Field::Key), chinese).await
        else {
            return;
        };
        let _ = weak.update(cx, |m, cx| {
            if !m.writable || m.intelligence.models[index].settings.as_ref() != Some(&settings) {
                return;
            }
            commit(m, settings.provider, field, value.trim());
            cx.notify();
        });
    })
    .detach();
}

fn commit(m: &mut ManagementWindow, provider: Provider, field: Field, value: &str) {
    let index = provider.general() as usize;
    let mut settings = Settings::load(provider);
    match field {
        Field::Key => {
            if !value.is_empty() {
                store(m, provider, Some(value));
            }
            return;
        }
        Field::Model => settings.model = value.into(),
        Field::Url => settings.url = value.into(),
    }
    if !settings.valid() {
        m.intelligence.models[index].result = Some(Err(Failure::Connection));
        return;
    }
    m.intelligence.models[index].expanded = false;
    if m.intelligence.models[index].settings.as_ref() == Some(&settings) {
        return;
    }
    Mac::set_preference_fields(provider.fields(), &settings.model, &settings.url);
    let list = std::mem::take(&mut m.intelligence.models[index].models);
    changed(m, provider);
    if matches!(field, Field::Model) {
        m.intelligence.models[index].models = list;
    }
}

fn store(m: &mut ManagementWindow, provider: Provider, key: Option<&str>) {
    match provider.store(key) {
        Ok(()) => changed(m, provider),
        Err(err) => m.intelligence.models[provider.general() as usize].result = Some(Err(err)),
    }
}

fn changed(m: &mut ManagementWindow, provider: Provider) {
    m.intelligence.changed();
    if !provider.general() {
        Mac::set_preference_bool(Pref::CLASSIFICATION_KEY_VERIFIED, false);
        Mac::set_preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, false);
        queue::invalidate();
        if Provider::selected(true) == Provider::Chat {
            m.intelligence.models[1].reusable = m.intelligence.models[1].masked.is_none()
                && Settings::load(Provider::Chat).url() == Provider::Chat.default_url()
                && matches!(Provider::Decisions.key(), Ok(Some(_)));
        }
    }
    m.intelligence.models[provider.general() as usize] = Model::load(provider, true);
}

fn request(m: &mut ManagementWindow, index: usize, listing: bool, cx: &mut Cx) {
    let model = &mut m.intelligence.models[index];
    let Some(settings) = model.settings.clone() else {
        return;
    };
    if model.request.is_some() {
        return;
    }
    let id = uuid::Uuid::new_v4();
    model.request = Some(id);
    model.result = None;
    let path = m.database.clone();
    cx.spawn(async move |weak, cx| {
        let result = cx
            .background_spawn(async move {
                let client = settings.connect()?;
                if listing {
                    client.models().map(|names| (names, None))
                } else {
                    client.test(&path).map(|name| (Vec::new(), name))
                }
            })
            .await;
        let _ = weak.update(cx, |m, cx| {
            if !m.writable || m.intelligence.models[index].request != Some(id) {
                return;
            }
            let connected = m.t("Connected");
            let actual = m.t("Connected · %@");
            let model = &mut m.intelligence.models[index];
            model.request = None;
            match result {
                Ok((names, _)) if listing => {
                    model.models = names;
                    model.expanded = true;
                }
                Ok((_, name)) => {
                    if index == 0 {
                        Mac::set_preference_bool(Pref::CLASSIFICATION_KEY_VERIFIED, true);
                        Mac::set_preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, false);
                        m.intelligence.usage = db::usage(&m.database).ok();
                        queue::invalidate();
                    }
                    model.result = Some(Ok(name.map_or(connected, |v| actual.replace("%@", &v))));
                }
                Err(err) => {
                    if index == 0 && err == Failure::InvalidKey {
                        Mac::set_preference_bool(Pref::CLASSIFICATION_KEY_VERIFIED, false);
                        Mac::set_preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, true);
                        queue::invalidate();
                    }
                    model.result = Some(Err(err));
                }
            }
            cx.notify();
        });
    })
    .detach();
}
