use super::*;
use crate::text_input::{TextChanged, TextInput};
use gpui::{Entity, Window, rgb};
use wdrop_intelligence::mask_api_key;

mod picker;
pub(super) use picker::Picker;

struct ModelInputs {
    url: Entity<TextInput>,
    name: Entity<TextInput>,
    key: Entity<TextInput>,
    editing_key: bool,
}

impl ModelInputs {
    fn new(settings: &Settings, manager: &ManagementWindow, cx: &mut Cx) -> Self {
        let mut field = |placeholder: &str, value: &str, masked| {
            let input = cx.new(|cx| {
                let mut input =
                    TextInput::with_placeholder(cx, placeholder.to_owned().into(), masked)
                        .with_tab_stop();
                input.set_text(value, cx);
                input
            });
            cx.subscribe(&input, |_, _, _: &TextChanged, cx| cx.notify())
                .detach();
            input
        };
        let provider = settings.provider();
        Self {
            url: field(provider.default_url(), settings.raw_url(), false),
            name: field(provider.default_model(), settings.raw_model(), false),
            key: field(&manager.t("Paste your API key"), "", true),
            editing_key: false,
        }
    }
}

enum ModelResult {
    Connected(Option<String>),
    EmptyList,
    Failed(Failure),
}

#[derive(Default)]
pub(super) struct Model {
    settings: Option<Settings>,
    inputs: Option<ModelInputs>,
    saved: bool,
    masked_key: Option<String>,
    reusable: bool,
    models: Vec<String>,
    request: Option<uuid::Uuid>,
    result: Option<ModelResult>,
}

impl Model {
    pub(super) fn uses_local_http(&self) -> bool {
        self.settings
            .as_ref()
            .is_some_and(|settings| settings.inner.uses_local_http())
    }

    pub(super) fn load(provider: Provider, manager: &ManagementWindow, cx: &mut Cx) -> Self {
        let settings = Settings::load(provider);
        let mut model = Self::default();
        if manager.writable {
            if manager.section == Section::Settings(SettingsPage::Models) {
                model.inputs = Some(ModelInputs::new(&settings, manager, cx));
            }
            match client::read_key(provider) {
                Ok(Some(secret)) => {
                    model.saved = true;
                    model.masked_key = Some(mask_api_key(&secret));
                }
                Err(error) => model.result = Some(ModelResult::Failed(error)),
                Ok(None) => {
                    model.reusable = provider == Provider::Chat
                        && matches!(client::read_key(Provider::Decisions), Ok(Some(_)))
                }
            }
        }
        model.settings = Some(settings);
        model
    }

    fn draft(&self, cx: &App) -> Option<Settings> {
        let mut draft = self.settings.clone()?;
        if let Some(inputs) = &self.inputs {
            draft.set_model(inputs.name.read(cx).text().trim().to_owned());
            draft.set_url(inputs.url.read(cx).text().trim().to_owned());
        }
        Some(draft)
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
                Some(ModelResult::Failed(
                    Failure::Keychain | Failure::KeychainSave | Failure::MissingKey
                ))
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
    let Some(settings) = model.draft(form.cx) else {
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
    let mut services = div()
        .flex()
        .flex_wrap()
        .max_w(gpui::relative(0.82))
        .justify_end()
        .gap(px(6.));
    for option in options {
        services = services.child(form.choice(
            option.account(),
            option.name().into(),
            provider == option,
            move |manager, cx| {
                if client::selected_provider(is_general) == option {
                    return;
                }
                commit_draft(manager, index, cx);
                client::select_provider(option);
                reload(manager, option, cx);
            },
        ));
    }
    let mut rows = vec![form.icon_row("server.rack", "Service", None, services)];
    let mut address = String::new();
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
    if settings.inner.uses_local_http() {
        address.push_str(local_gateway_notice(form.m.chinese));
    }
    let mut keys = field_controls();
    if let Some(inputs) = &model.inputs {
        rows.push(form.icon_row(
            "network",
            "Server Address",
            None,
            text_field(("server", index), &inputs.url, 320., form),
        ));
        if model.saved && !inputs.editing_key {
            keys = keys
                .child(
                    form.button(("api-key", index), "Change", true, move |manager, _| {
                        if let Some(inputs) = &mut manager.intelligence.models[index].inputs {
                            inputs.editing_key = true;
                        }
                    }),
                )
                .child(
                    form.button(("remove-key", index), "Remove", true, move |manager, cx| {
                        commit_draft(manager, index, cx);
                        store(manager, provider, None, cx);
                    }),
                );
        } else {
            let can_save = !inputs.key.read(form.cx).text().trim().is_empty() && settings.valid();
            keys = keys
                .child(text_field(("key-input", index), &inputs.key, 240., form))
                .child(
                    form.button(("save-key", index), "Save", can_save, move |manager, cx| {
                        save_key(manager, index, cx);
                    }),
                );
            if inputs.editing_key {
                keys = keys.child(form.button(
                    ("cancel-key", index),
                    "Cancel",
                    true,
                    move |manager, cx| {
                        if let Some(inputs) = &mut manager.intelligence.models[index].inputs {
                            inputs.editing_key = false;
                            inputs.key.update(cx, |input, cx| input.set_text("", cx));
                        }
                    },
                ));
            }
        }
    } else {
        rows.push(form.icon_row("network", "Server Address", Some(settings.url()), div()));
        keys = keys.child(form.t("Read-only (cannot add or edit)"));
    }
    let status_text = model.key_status(form.m.chinese);
    rows.push(form.icon_row("key", "API Key", status_text.as_deref(), keys));
    if model.reusable && settings.url() == Provider::Chat.default_url() {
        rows.push(form.row(
            "OpenAI",
            None,
            form.button(
                "reuse-key",
                "Use the OpenAI Key from the Decision Model",
                true,
                |manager, cx| {
                    if !commit_draft(manager, 1, cx)
                        || Settings::load(Provider::Chat).url() != Provider::Chat.default_url()
                    {
                        return;
                    }
                    match client::read_key(Provider::Decisions) {
                        Ok(Some(key)) => store(manager, Provider::Chat, Some(&key), cx),
                        _ => {
                            manager.intelligence.models[1].result =
                                Some(ModelResult::Failed(Failure::Keychain));
                        }
                    }
                },
            ),
        ));
    }
    let ready = model.has_key() && settings.valid() && model.request.is_none();
    let mut model_actions = field_controls();
    if let Some(inputs) = &model.inputs {
        let field = text_field(("edit-model", index), &inputs.name, 240., form)
            .when(!settings.model().is_empty(), |field| {
                field.tooltip(controls::help(settings.model().to_owned(), form.dark))
            });
        model_actions = model_actions.child(field);
    }
    model_actions = model_actions.child(picker::button(form, index, ready));
    let name = model.inputs.is_none().then_some(settings.model());
    rows.push(form.icon_row("cpu", "Model", name, model_actions));
    let mut actions = div().flex().items_center().gap(px(6.));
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
    let status = connection_status(form, model, &settings);
    actions = actions
        .child(div().flex_1())
        .children(status)
        .child(form.button(
            ("test-model", index),
            "Test Connection",
            ready && !settings.model().is_empty(),
            move |m, cx| request(m, index, false, cx),
        ));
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
    rows.push(actions.into_any_element());
    let footer = [address.trim(), &form.t(info)]
        .into_iter()
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    form.section_with(title, rows, None, Some(form.footer(footer)))
}

fn field_controls() -> Div {
    div()
        .flex()
        .min_w_0()
        .max_w(gpui::relative(0.78))
        .items_center()
        .gap(px(6.))
}

fn text_field(
    id: (&'static str, usize),
    input: &Entity<TextInput>,
    width: f32,
    form: &Form,
) -> Stateful<Div> {
    let focus = input.read(form.cx).focus_handle().clone();
    let dark = form.dark;
    div()
        .debug_selector(|| format!("{}-{}", id.0, id.1))
        .id(id)
        .w(px(width))
        .max_w(gpui::relative(0.78))
        .min_w(px(70.))
        .h(px(30.))
        .px(px(9.))
        .flex()
        .items_center()
        .rounded(px(7.))
        .border_1()
        .border_color(crate::card_border_color(dark))
        .bg(rgb(if dark { 0x1e1e20 } else { 0xf7f7f9 }))
        .in_focus(move |field| field.border_color(controls::accent(dark)))
        .on_mouse_down(gpui::MouseButton::Left, move |_, window, _| {
            window.focus(&focus)
        })
        .child(input.clone())
}

fn connection_status(form: &Form, model: &Model, draft: &Settings) -> Option<Div> {
    let warning = "exclamationmark.triangle.fill";
    let success = "checkmark.circle.fill";
    let green = rgb(0x34c759);
    let red = rgb(0xff3b30);
    if !draft.valid() {
        return Some(form.badge(Failure::Connection.message(form.m.chinese), warning, red));
    }
    let current = model.settings.as_ref() == Some(draft);
    let (label, icon, color) = match model.result.as_ref().filter(|_| current) {
        Some(ModelResult::Connected(name)) => {
            let label = match name {
                Some(name) => form.t("Connected · %@").replace("%@", name),
                None => form.t("Connected"),
            };
            (label, success, green)
        }
        Some(ModelResult::Failed(error)) => (error.message(form.m.chinese), warning, red),
        Some(ModelResult::EmptyList) => {
            let message = if form.m.chinese {
                "服务未返回可用模型，请手动输入模型名称。"
            } else {
                "No models returned. Enter a model name manually."
            };
            (message.to_owned(), warning, rgb(0xff9f0a))
        }
        None if current && model.request.is_some() => (
            form.t("Working"),
            "arrow.triangle.2.circlepath",
            crate::secondary_text_color(form.dark),
        ),
        None if model.has_key() && draft.model().is_empty() => {
            (form.t("Choose a model first."), warning, rgb(0xff9f0a))
        }
        None if current
            && !draft.provider().general()
            && model.saved
            && Platform::preference_bool(Pref::CLASSIFICATION_KEY_VERIFIED, false) =>
        {
            (form.t("API key verified"), success, green)
        }
        None => return None,
    };
    Some(form.badge(label, icon, color))
}

pub(super) fn local_gateway_notice(chinese: bool) -> &'static str {
    if chinese {
        "\nwdrop 通过 HTTP 连接本机网关，网关可能将请求转发到远程服务。"
    } else {
        "\nwdrop connects to a local gateway over HTTP. The gateway may forward requests to a remote service."
    }
}

impl ManagementWindow {
    pub(in crate::management) fn commit_model_drafts(&mut self, cx: &App) {
        if self.section != Section::Settings(SettingsPage::Models) || !self.writable {
            return;
        }
        self.intelligence.model_picker = None;
        for index in 0..self.intelligence.models.len() {
            commit_draft(self, index, cx);
            self.intelligence.models[index].inputs = None;
        }
    }

    pub(in crate::management) fn submit_model_input(
        &mut self,
        window: &Window,
        cx: &mut Cx,
    ) -> bool {
        if !self.writable || self.section != Section::Settings(SettingsPage::Models) {
            return false;
        }
        for (index, model) in self.intelligence.models.iter().enumerate() {
            let Some(inputs) = &model.inputs else {
                continue;
            };
            let focused = |input: &Entity<TextInput>| {
                let input = input.read(cx);
                input.focus_handle().is_focused(window) && !input.is_composing()
            };
            if focused(&inputs.key) {
                save_key(self, index, cx);
            } else if focused(&inputs.name) || focused(&inputs.url) {
                commit_draft(self, index, cx);
            } else {
                continue;
            }
            cx.notify();
            return true;
        }
        false
    }
}

fn commit_draft(manager: &mut ManagementWindow, index: usize, cx: &App) -> bool {
    let model = &mut manager.intelligence.models[index];
    let Some(draft) = model.draft(cx) else {
        return false;
    };
    if !manager.writable || !draft.valid() {
        return false;
    }
    if model.settings.as_ref() == Some(&draft) {
        return true;
    }
    let provider = draft.provider();
    Platform::set_preference_fields(provider.fields(), draft.raw_model(), draft.raw_url());
    if model
        .settings
        .as_ref()
        .is_some_and(|saved| saved.url() != draft.url())
    {
        model.models.clear();
    }
    model.settings = Some(draft);
    model.request = None;
    model.result = None;
    changed(manager, provider);
    true
}

fn save_key(manager: &mut ManagementWindow, index: usize, cx: &mut Cx) {
    let model = &manager.intelligence.models[index];
    let (Some(settings), Some(inputs)) = (&model.settings, &model.inputs) else {
        return;
    };
    let provider = settings.provider();
    let value = inputs.key.read(cx).text().trim().to_owned();
    if !value.is_empty() && commit_draft(manager, index, cx) {
        store(manager, provider, Some(&value), cx);
    }
}

fn store(manager: &mut ManagementWindow, provider: Provider, key: Option<&str>, cx: &mut Cx) {
    match client::store_key(provider, key) {
        Ok(()) => reload(manager, provider, cx),
        Err(err) => {
            let model = &mut manager.intelligence.models[provider.general() as usize];
            model.request = None;
            model.result = Some(ModelResult::Failed(err));
        }
    }
}

fn reload(manager: &mut ManagementWindow, provider: Provider, cx: &mut Cx) {
    manager.intelligence.models[provider.general() as usize] = Model::load(provider, manager, cx);
    changed(manager, provider);
}

fn changed(m: &mut ManagementWindow, provider: Provider) {
    m.intelligence.changed();
    if !provider.general() {
        Platform::set_preference_bool(Pref::CLASSIFICATION_KEY_VERIFIED, false);
        Platform::set_preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, false);
        queue::invalidate();
        if client::selected_provider(true) == Provider::Chat {
            m.intelligence.models[1].reusable = !m.intelligence.models[1].saved
                && matches!(client::read_key(Provider::Decisions), Ok(Some(_)));
        }
    }
}

fn request(m: &mut ManagementWindow, index: usize, listing: bool, cx: &mut Cx) {
    if !commit_draft(m, index, cx) {
        return;
    }
    let model = &mut m.intelligence.models[index];
    let Some(settings) = model.settings.clone() else {
        return;
    };
    if !model.has_key() || (!listing && settings.model().is_empty()) || model.request.is_some() {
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
            let model = &mut m.intelligence.models[index];
            model.request = None;
            match result {
                Ok((names, _)) if listing => {
                    model.models = names;
                    if model.models.is_empty() {
                        model.result = Some(ModelResult::EmptyList);
                    }
                }
                Ok((_, name)) => {
                    if index == 0 {
                        Platform::set_preference_bool(Pref::CLASSIFICATION_KEY_VERIFIED, true);
                        Platform::set_preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, false);
                        m.intelligence.usage = db::usage(&m.database).ok();
                        queue::invalidate();
                    }
                    model.result = Some(ModelResult::Connected(name));
                }
                Err(err) => model.result = Some(ModelResult::Failed(err)),
            }
            if listing
                && let Some(picker) = &mut m.intelligence.model_picker
                && picker.index == index
            {
                if model.result.is_some() {
                    m.intelligence.model_picker = None;
                } else {
                    picker.filter(model, cx);
                }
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
            model.result = Some(ModelResult::Failed(failure));
            assert!(!model.configured());
        }
    }

    #[cfg(feature = "native-smoke")]
    #[gpui::test]
    fn model_settings_persist_credentials_without_keychain_access(cx: &mut gpui::TestAppContext) {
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
        view.update(cx, |m, cx| {
            for provider in [
                Provider::Jev,
                Provider::Decisions,
                Provider::Anthropic,
                Provider::Chat,
                Provider::Responses,
                Provider::ResponsesClassifier,
            ] {
                client::select_provider(provider);
                reload(m, provider, cx);
                let index = provider.general() as usize;
                assert!(!m.intelligence.models[index].configured());
                let key = uuid::Uuid::new_v4().to_string();
                let inputs = m.intelligence.models[index].inputs.as_ref().unwrap();
                inputs
                    .name
                    .update(cx, |input, cx| input.set_text("selected-model", cx));
                inputs.url.update(cx, |input, cx| {
                    input.set_text("https://fixture.invalid", cx)
                });
                inputs.key.update(cx, |input, cx| input.set_text(&key, cx));
                save_key(m, index, cx);
                let model = &m.intelligence.models[index];
                assert!(model.configured());
                assert!(model.key_status(false).unwrap().starts_with("Configured"));
                assert!(model.key_status(true).unwrap().starts_with("已配置"));
                assert!(client::read_key(provider).unwrap().as_ref() == Some(&key));
                m.writable = false;
                assert!(!Model::load(provider, m, cx).configured());
                m.writable = true;
                assert_eq!(
                    Platform::preference_fields(provider.fields()),
                    ("selected-model".into(), "https://fixture.invalid".into())
                );
                store(m, provider, None, cx);
                assert!(!m.intelligence.models[index].configured());
                assert!(client::read_key(provider).unwrap().is_none());
            }
        });
    }
}
