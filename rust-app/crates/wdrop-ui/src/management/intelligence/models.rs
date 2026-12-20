use super::*;
use crate::text_input::TextInput;
use wdrop_intelligence::mask_api_key;
use wdrop_platform::CAPABILITIES;

#[derive(Default)]
pub(super) struct Model {
    pub(super) settings: Option<Settings>,
    saved: bool,
    masked_key: Option<String>,
    reusable: bool,
    models: Vec<String>,
    expanded: bool,
    request: Option<uuid::Uuid>,
    result: Option<Result<String, Failure>>,
    pub(super) model_input: Option<gpui::Entity<TextInput>>,
    pub(super) url_input: Option<gpui::Entity<TextInput>>,
    pub(super) key_input: Option<gpui::Entity<TextInput>>,
    pub(super) editing_key: bool,
}

impl Model {
    pub(super) fn uses_local_http(&self) -> bool {
        self.settings
            .as_ref()
            .is_some_and(|settings| settings.inner.uses_local_http())
    }

    pub fn load(provider: Provider, writable: bool) -> Self {
        let settings = Settings::load(provider);
        let mut model = Self::default();
        if writable {
            match client::read_key(provider) {
                Ok(Some(secret)) => {
                    model.saved = true;
                    model.masked_key = Some(mask_api_key(&secret));
                }
                Err(error) => model.result = Some(Err(error)),
                Ok(None) => {
                    model.reusable = provider == Provider::Chat
                        && settings.url() == provider.default_url()
                        && matches!(client::read_key(Provider::Decisions), Ok(Some(_)))
                }
            }
        }
        model.settings = Some(settings);
        model
    }

    fn key_status(&self, chinese: bool) -> Option<String> {
        if !self.has_key() {
            return None;
        }
        let configured = crate::localized("Configured", chinese, false);
        Some(match &self.masked_key {
            Some(mask) => format!("{configured} · {mask}"),
            None => configured.to_owned(),
        })
    }

    fn has_key(&self) -> bool {
        self.saved
            && !matches!(
                self.result,
                Some(Err(Failure::Keychain
                    | Failure::KeychainSave
                    | Failure::MissingKey))
            )
    }

    pub(super) fn needs_model(&self) -> bool {
        self.has_key()
            && self
                .settings
                .as_ref()
                .is_some_and(|settings| settings.model().is_empty())
    }

    pub fn configured(&self) -> bool {
        self.has_key()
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
    let provider = settings.provider();
    let is_general = provider.general();
    let title = if is_general {
        "General Model"
    } else {
        "Decision Model"
    };
    let options = if is_general {
        [Provider::Anthropic, Provider::Chat, Provider::Responses]
    } else {
        [
            Provider::Jev,
            Provider::Decisions,
            Provider::ResponsesClassifier,
        ]
    };
    let mut services = div().flex().flex_wrap().justify_end().gap(px(6.));
    for option in options {
        services = services.child(form.choice(
            option.account(),
            option.name().into(),
            provider == option,
            move |m, cx| {
                m.intelligence.commit_model_drafts(cx);
                if client::selected_provider(is_general) == option {
                    return;
                }
                client::select_provider(option);
                changed(m, option);
            },
        ));
    }
    let mut rows = vec![form.icon_row("server.rack", "Service", None, services)];
    let mut address = settings.url().to_owned();
    match provider {
        Provider::Responses | Provider::ResponsesClassifier => address.push_str(if form.m.chinese {
            "\n填写 API 基地址，不含 /responses。仅本机回环 IP 加端口可用 HTTP，根地址自动补 /v1。"
        } else {
            "\nEnter the API base without /responses. HTTP requires a loopback IP and port. A bare origin uses /v1."
        }),
        Provider::Decisions => address.push_str(&format!(
            "\n{}",
            form.t("For Azure OpenAI, enter https://<resource>.openai.azure.com/openai/v1.")
        )),
        Provider::Chat => address.push_str(if form.m.chinese {
            "\n兼容 OpenAI Chat Completions。填写 API 基地址，不含 /chat/completions。本机回环 IP 加端口可用 HTTP。"
        } else {
            "\nEnter the API base without /chat/completions. HTTP requires a loopback IP and port."
        }),
        _ => {}
    }
    if model.uses_local_http() {
        address.push_str(local_gateway_notice(form.m.chinese));
    }
    let address_control: AnyElement = if let Some(input) = model.url_input.clone() {
        text_field(input, 320., form.dark).into_any_element()
    } else {
        form.button(("server", index), "Edit", true, move |m, cx| {
            edit(m, index, Field::Url, cx)
        })
        .into_any_element()
    };
    let address_description = model.url_input.is_none().then_some(address.as_str());
    rows.push(form.icon_row(
        "network",
        "Server Address",
        address_description,
        address_control,
    ));
    let saved = model.saved;
    let mut keys = controls();
    if saved && !model.editing_key {
        keys = keys.child(
            form.button(("api-key", index), "Change", true, move |m, _| {
                m.intelligence.models[index].editing_key = true;
            }),
        );
        keys = keys.child(
            form.button(("remove-key", index), "Remove", true, move |m, _| {
                store(m, provider, None)
            }),
        );
    } else {
        if let Some(input) = model.key_input.clone() {
            keys = keys.child(text_field(input, 240., form.dark));
        }
        keys = keys.child(form.button(("save-key", index), "Save", true, save_inline_key));
        if model.editing_key {
            keys = keys.child(
                form.button(("cancel-key", index), "Cancel", true, move |m, _| {
                    if let Some(model) = m.intelligence.models.get_mut(index) {
                        model.editing_key = false;
                    }
                }),
            );
        }
    }
    let status_text = model.key_status(form.m.chinese);
    rows.push(form.icon_row("key", "API Key", status_text.as_deref(), keys));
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
                    match client::read_key(Provider::Decisions) {
                        Ok(Some(key)) => store(m, Provider::Chat, Some(&key)),
                        _ => m.intelligence.models[1].result = Some(Err(Failure::Keychain)),
                    }
                },
            ),
        ));
    }
    let mut model_actions = controls();
    if let Some(input) = model.model_input.clone() {
        model_actions = model_actions.child(text_field(input, 240., form.dark));
    }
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
    let ready = model.has_key() && settings.valid() && model.request.is_none();
    model_actions =
        model_actions.child(
            form.button(("load-models", index), load, ready, move |m, cx| {
                m.intelligence.commit_model_drafts(cx);
                request(m, index, true, cx)
            }),
        );
    let name = if settings.model().is_empty() {
        form.t("Choose a model first.")
    } else {
        settings.model().into()
    };
    let model_description = model.model_input.is_none().then_some(name.as_str());
    rows.push(form.icon_row("cpu", "Model", model_description, model_actions));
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
            let selected = settings.model() == name;
            let id = if is_general {
                "general-model"
            } else {
                "decision-model"
            };
            list = list.child(form.action(
                choice_button((id, i), name, selected, form.dark).flex_shrink_0(),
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
        ready && model.configured(),
        move |m, cx| {
            m.intelligence.commit_model_drafts(cx);
            request(m, index, false, cx)
        },
    ));
    let status = match &model.result {
        Some(Ok(text)) => text.clone(),
        Some(Err(err)) => err.message(form.m.chinese),
        None if model.request.is_some() => form.t("Working"),
        None if !is_general
            && saved
            && Platform::preference_bool(Pref::CLASSIFICATION_KEY_VERIFIED, false) =>
        {
            form.t("API key verified")
        }
        None => form.t("Status"),
    };
    let info = if provider == Provider::ResponsesClassifier {
        if form.m.chinese {
            "智能分类会将条目摘要和类目列表发送到 Responses 接口。仅接受列表中的类目及置信度。"
        } else {
            "Smart Categories sends item summaries and categories to Responses. Only a listed category and confidence are accepted."
        }
    } else if is_general {
        "Suggest Categories uses it to propose new categories. Nothing is sent until you start it in Category List and confirm."
    } else {
        "Smart Categories uses it to pick a category from the list. It only returns decisions and can't write text."
    };
    rows.push(row(
        &status,
        None,
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(form.badge(&status, test_icon(&status), test_color(&status)))
            .child(actions),
        form.dark,
    ));
    form.section_with(title, rows, None, Some(form.footer(form.t(info))))
}

fn text_field(input: gpui::Entity<TextInput>, width: f32, dark: bool) -> Div {
    div()
        .w(px(width))
        .max_w(px(width))
        .h(px(30.))
        .px(px(9.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .rounded(px(7.))
        .border_1()
        .border_color(crate::card_border_color(dark))
        .bg(gpui::rgb(if dark { 0x1e1e20 } else { 0xf7f7f9 }))
        .child(TextInput::element(input))
}

fn save_inline_key(m: &mut ManagementWindow, cx: &mut Cx) {
    let Some(index) = m
        .intelligence
        .models
        .iter()
        .position(|model| model.editing_key)
    else {
        return;
    };
    let Some(input) = m.intelligence.models[index].key_input.clone() else {
        return;
    };
    let value = input.read(cx).text().trim().to_owned();
    if value.is_empty() {
        return;
    }
    let provider = m.intelligence.models[index]
        .settings
        .as_ref()
        .map(Settings::provider);
    if let Some(provider) = provider {
        store(m, provider, Some(&value));
        m.intelligence.models[index].editing_key = false;
        input.update(cx, |input, cx| input.set_text("", cx));
    }
}

fn test_icon(status: &str) -> &'static str {
    if status.starts_with("Connected")
        || status.starts_with("已连接")
        || status == "API key verified"
        || status == "API key 已验证"
    {
        "checkmark.circle.fill"
    } else if status == "Working" || status == "工作中" || status == "Status" || status == "状态"
    {
        "arrow.triangle.2.circlepath"
    } else if status == "Choose a model first." {
        "exclamationmark.triangle.fill"
    } else {
        "exclamationmark.triangle.fill"
    }
}

fn test_color(status: &str) -> gpui::Rgba {
    if status.starts_with("Connected")
        || status.starts_with("已连接")
        || status == "API key verified"
        || status == "API key 已验证"
    {
        gpui::rgb(0x34c759)
    } else if status == "Choose a model first." {
        gpui::rgb(0xff9f0a)
    } else if status == "Status" || status == "状态" || status == "Working" || status == "工作中"
    {
        gpui::rgb(0x8e8e93)
    } else {
        gpui::rgb(0xff3b30)
    }
}

pub(super) fn local_gateway_notice(chinese: bool) -> &'static str {
    if chinese {
        "\nwdrop 通过 HTTP 连接本机网关，网关可能将请求转发到远程服务。"
    } else {
        "\nwdrop connects to a local gateway over HTTP. The gateway may forward requests to a remote service."
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy)]
pub(crate) enum Field {
    Key,
    Model,
    Url,
}

fn edit(m: &mut ManagementWindow, index: usize, field: Field, cx: &mut Cx) {
    let Some(settings) = m.intelligence.models[index].settings.clone() else {
        return;
    };
    let provider = settings.provider();
    let (title, hint, initial, secure) = match field {
        Field::Key => (
            m.t("API Key"),
            provider.name().to_owned(),
            String::new(),
            true,
        ),
        Field::Model => (
            m.t("Model"),
            provider.default_model().to_owned(),
            settings.raw_model().to_owned(),
            false,
        ),
        Field::Url => (
            m.t("Server Address"),
            provider.default_url().to_owned(),
            settings.raw_url().to_owned(),
            false,
        ),
    };
    if !CAPABILITIES.native_dialogs.available() {
        m.open_text_prompt(
            title,
            hint,
            initial,
            secure,
            None,
            Box::new(move |m, primary, _, cx| {
                if !m.writable || m.intelligence.models[index].settings.as_ref() != Some(&settings)
                {
                    return;
                }
                commit(m, provider, field, primary.trim());
                cx.notify();
            }),
            cx,
        );
        return;
    }

    let prompt_title = if hint.is_empty() || matches!(field, Field::Key) {
        title
    } else {
        format!("{title} · {hint}")
    };
    let chinese = m.chinese;
    cx.spawn(async move |weak, cx| {
        let Some(value) = Platform::prompt_text(&prompt_title, &initial, secure, chinese).await
        else {
            return;
        };
        let _ = weak.update(cx, |m, cx| {
            if !m.writable || m.intelligence.models[index].settings.as_ref() != Some(&settings) {
                return;
            }
            commit(m, provider, field, value.trim());
            cx.notify();
        });
    })
    .detach();
}

pub(super) fn commit(m: &mut ManagementWindow, provider: Provider, field: Field, value: &str) {
    let index = provider.general() as usize;
    let mut settings = Settings::load(provider);
    match field {
        Field::Key => {
            if !value.is_empty() {
                store(m, provider, Some(value));
            }
            return;
        }
        Field::Model => settings.set_model(value.into()),
        Field::Url => settings.set_url(value.into()),
    }
    if !settings.valid() {
        m.intelligence.models[index].result = Some(Err(Failure::Connection));
        return;
    }
    m.intelligence.models[index].expanded = false;
    if m.intelligence.models[index].settings.as_ref() == Some(&settings) {
        return;
    }
    Platform::set_preference_fields(provider.fields(), settings.raw_model(), settings.raw_url());
    let list = std::mem::take(&mut m.intelligence.models[index].models);
    changed(m, provider);
    if matches!(field, Field::Model) {
        m.intelligence.models[index].models = list;
    }
}

fn store(m: &mut ManagementWindow, provider: Provider, key: Option<&str>) {
    match client::store_key(provider, key) {
        Ok(()) => changed(m, provider),
        Err(err) => {
            let model = &mut m.intelligence.models[provider.general() as usize];
            model.request = None;
            model.result = Some(Err(err));
        }
    }
}

fn changed(m: &mut ManagementWindow, provider: Provider) {
    m.intelligence.changed();
    if !provider.general() {
        Platform::set_preference_bool(Pref::CLASSIFICATION_KEY_VERIFIED, false);
        Platform::set_preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, false);
        queue::invalidate();
        if client::selected_provider(true) == Provider::Chat {
            m.intelligence.models[1].reusable = !m.intelligence.models[1].saved
                && Settings::load(Provider::Chat).url() == Provider::Chat.default_url()
                && matches!(client::read_key(Provider::Decisions), Ok(Some(_)));
        }
    }
    m.intelligence.models[provider.general() as usize] = Model::load(provider, true);
}

fn request(m: &mut ManagementWindow, index: usize, listing: bool, cx: &mut Cx) {
    let model = &mut m.intelligence.models[index];
    let Some(settings) = model.settings.clone() else {
        return;
    };
    if !m.writable
        || !model.has_key()
        || !settings.valid()
        || (!listing && !model.configured())
        || model.request.is_some()
    {
        return;
    }
    let id = uuid::Uuid::new_v4();
    model.request = Some(id);
    model.result = None;
    let path = m.database.clone();
    cx.spawn(async move |weak, cx| {
        let result = cx
            .background_spawn(async move {
                if listing {
                    settings.models().map(|names| (names, None))
                } else {
                    settings.test(&path).map(|name| (Vec::new(), name))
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
                    model.expanded = !model.models.is_empty();
                    if !model.expanded {
                        model.result = Some(Ok(if m.chinese {
                            "服务未返回可用模型，请手动输入模型名称。".into()
                        } else {
                            "No models returned. Enter a model name manually.".into()
                        }));
                    }
                }
                Ok((_, name)) => {
                    if index == 0 {
                        Platform::set_preference_bool(Pref::CLASSIFICATION_KEY_VERIFIED, true);
                        Platform::set_preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, false);
                        m.intelligence.usage = db::usage(&m.database).ok();
                        queue::invalidate();
                    }
                    model.result = Some(Ok(name.map_or(connected, |v| actual.replace("%@", &v))));
                }
                Err(err) => model.result = Some(Err(err)),
            }
            cx.notify();
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_failure_disables_previously_configured_models() {
        for failure in [
            Failure::Keychain,
            Failure::KeychainSave,
            Failure::MissingKey,
        ] {
            let mut model = Model {
                settings: Some(Settings {
                    inner: wdrop_intelligence::Settings::load(
                        Provider::Jev,
                        String::new(),
                        String::new(),
                    ),
                }),
                saved: true,
                ..Model::default()
            };
            assert!(model.configured());
            model.result = Some(Err(failure));
            assert!(!model.configured());
        }
    }

    #[cfg(all(feature = "native-smoke", target_os = "macos"))]
    #[gpui::test]
    fn model_settings_persist_credentials_only_in_keychain(cx: &mut gpui::TestAppContext) {
        use crate::management::Destination;
        if !credentials::in_fixture_process() {
            return;
        }
        struct Cleanup;
        impl Drop for Cleanup {
            fn drop(&mut self) {
                for provider in [
                    Provider::Jev,
                    Provider::Decisions,
                    Provider::Anthropic,
                    Provider::Chat,
                    Provider::Responses,
                    Provider::ResponsesClassifier,
                ] {
                    let _ = client::store_key(provider, None);
                }
                Platform::clear_smoke_preferences();
            }
        }
        Platform::isolate_smoke_preferences();
        let _cleanup = Cleanup;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wdrop.sqlite");
        wdrop_persistence::DatabaseWriter::open(&path).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            ManagementWindow::new(path, true, false, Destination::Settings, window, cx)
        });
        view.update(cx, |m, cx| m.settings_page(SettingsPage::Models, cx));
        cx.run_until_parked();
        view.update(cx, |m, _| {
            for provider in [
                Provider::Jev,
                Provider::Decisions,
                Provider::Anthropic,
                Provider::Chat,
                Provider::Responses,
                Provider::ResponsesClassifier,
            ] {
                client::select_provider(provider);
                changed(m, provider);
                let index = provider.general() as usize;
                commit(m, provider, Field::Model, "selected-model");
                commit(m, provider, Field::Url, "https://fixture.invalid");
                assert!(!m.intelligence.models[index].configured());
                let key = uuid::Uuid::new_v4().to_string();
                commit(m, provider, Field::Key, &key);
                let model = &m.intelligence.models[index];
                assert!(model.configured());
                assert!(model.key_status(false).unwrap().starts_with("Configured"));
                assert!(model.key_status(true).unwrap().starts_with("已配置"));
                assert!(client::read_key(provider).unwrap().as_ref() == Some(&key));
                assert!(!Model::load(provider, false).configured());
                assert_eq!(
                    Platform::preference_fields(provider.fields()),
                    ("selected-model".into(), "https://fixture.invalid".into())
                );
                store(m, provider, None);
                assert!(!m.intelligence.models[index].configured());
                assert!(client::read_key(provider).unwrap().is_none());
            }
        });
    }
}
