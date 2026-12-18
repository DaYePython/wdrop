use super::credentials::KeychainCredentialStore;
use super::{Platform, Pref, catalog::Catalog, db};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, time::Duration};
use url::Url;

const MIGRATED: &str = "classification.hasMigratedServiceSettings";
pub(super) const QUESTION: &str =
    "A macOS user saved this item. Which category best describes its content?";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Provider {
    Jev,
    Decisions,
    Anthropic,
    Chat,
}

impl Provider {
    pub fn selected(general: bool) -> Self {
        let key = if general {
            Pref::GENERAL_MODEL_PROVIDER
        } else {
            Pref::CLASSIFICATION_PROVIDER
        };
        match (general, Platform::preference_string(key, "").as_str()) {
            (false, "openAI") => Self::Decisions,
            (false, _) => Self::Jev,
            (true, "openAI") => Self::Chat,
            (true, _) => Self::Anthropic,
        }
    }

    pub fn general(self) -> bool {
        matches!(self, Self::Anthropic | Self::Chat)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Jev => "TypeSafe Jev",
            Self::Decisions => "OpenAI Decisions API",
            Self::Anthropic => "Anthropic API",
            Self::Chat => "OpenAI API",
        }
    }

    pub fn account(self) -> &'static str {
        match self {
            Self::Jev => "typeSafe",
            Self::Decisions => "openAI",
            Self::Anthropic => "generalModel.anthropic",
            Self::Chat => "generalModel.openAI",
        }
    }

    pub fn select(self) {
        let key = if self.general() {
            Pref::GENERAL_MODEL_PROVIDER
        } else {
            Pref::CLASSIFICATION_PROVIDER
        };
        Platform::set_preference_string(key, self.account().trim_start_matches("generalModel."));
    }

    pub fn default_url(self) -> &'static str {
        match self {
            Self::Jev => "https://api.typesafe.ai",
            Self::Anthropic => "https://api.anthropic.com/v1",
            _ => "https://api.openai.com/v1",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            Self::Jev => "jev-latest",
            Self::Decisions => "gpt-6-luna",
            Self::Anthropic => "claude-opus-5-5",
            Self::Chat => "",
        }
    }

    pub fn fields(self) -> &'static str {
        match self {
            Self::Jev => "classification.serviceSettings.typeSafe",
            Self::Decisions => "classification.serviceSettings.openAI",
            Self::Anthropic => "generalModel.serviceSettings.anthropic",
            Self::Chat => "generalModel.serviceSettings.openAI",
        }
    }

    pub fn key(self) -> Result<Option<String>, Failure> {
        KeychainCredentialStore::current().read(self)
    }

    pub fn store(self, value: Option<&str>) -> Result<(), Failure> {
        let store = KeychainCredentialStore::current();
        match value {
            Some(key) => store.save(self, key),
            None => store.delete(self),
        }
    }
}

pub(super) fn migrate() {
    if Platform::preference_bool(MIGRATED, false) {
        return;
    }
    let fields = Provider::selected(false).fields();
    let (model, url) = Platform::preference_fields(fields);
    if model.is_empty() && url.is_empty() {
        let old_model = Platform::preference_string(Pref::CLASSIFICATION_MODEL, "");
        let old_url = Platform::preference_string(Pref::CLASSIFICATION_BASE_URL, "");
        if !old_model.is_empty() || !old_url.is_empty() {
            Platform::set_preference_fields(fields, &old_model, &old_url);
        }
    }
    Platform::set_preference_bool(MIGRATED, true);
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Settings {
    pub provider: Provider,
    pub model: String,
    pub url: String,
}

impl Settings {
    pub fn load(provider: Provider) -> Self {
        let (model, url) = Platform::preference_fields(provider.fields());
        Self {
            provider,
            model,
            url,
        }
    }

    pub fn model(&self) -> &str {
        if self.model.is_empty() {
            self.provider.default_model()
        } else {
            &self.model
        }
    }

    pub fn url(&self) -> &str {
        if self.url.is_empty() {
            self.provider.default_url()
        } else {
            self.url.trim_end_matches('/')
        }
    }

    pub fn valid(&self) -> bool {
        Url::parse(self.url()).is_ok_and(|url| {
            url.scheme() == "https"
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
        })
    }

    pub fn connect(&self) -> Result<Client, Failure> {
        self.client(Purpose::Content)
    }

    // Explicit Settings actions use fixed probes and never accept item data.
    pub fn test(&self, database: &Path) -> Result<Option<String>, Failure> {
        self.client(Purpose::Setup)?.test(database)
    }

    pub fn models(&self) -> Result<Vec<String>, Failure> {
        self.client(Purpose::Setup)?.models()
    }

    fn client(&self, purpose: Purpose) -> Result<Client, Failure> {
        if !self.valid() {
            return Err(Failure::Connection);
        }
        let key = self.provider.key()?.ok_or(Failure::MissingKey)?;
        let timeout = if self.provider.general() { 120 } else { 30 };
        let agent = ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(timeout)))
            .build()
            .into();
        #[cfg(all(test, feature = "native-smoke", target_os = "macos"))]
        let agent = queue_tests::TRANSPORT.get().cloned().unwrap_or(agent);
        Ok(Client {
            purpose,
            settings: self.clone(),
            key,
            agent,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    Keychain,
    KeychainSave,
    MissingKey,
    Model,
    Connection,
    Offline,
    InvalidKey,
    RateLimit(u64),
    Server(u16),
    Rejected(u16),
    Configuration(u16),
    Length,
    Refused,
    Response,
    Storage,
    NotEnough(usize),
    CatalogFull(usize),
    Cancelled,
}

impl Failure {
    fn transport(error: ureq::Error) -> Self {
        use std::io::ErrorKind;
        match error {
            ureq::Error::Io(io)
                if matches!(
                    io.kind(),
                    ErrorKind::NetworkUnreachable
                        | ErrorKind::NetworkDown
                        | ErrorKind::NotConnected
                ) =>
            {
                Self::Offline
            }
            ureq::Error::BodyExceedsLimit(_) => Self::Response,
            _ => Self::Connection,
        }
    }

    pub fn item_error(self) -> bool {
        matches!(
            self,
            Self::Length | Self::Rejected(_) | Self::Refused | Self::Response
        )
    }

    pub fn message(self, chinese: bool) -> String {
        let key = match self {
            Self::Keychain => {
                return if chinese {
                    "无法访问钥匙串。"
                } else {
                    "Couldn't access the keychain."
                }
                .into();
            }
            Self::KeychainSave => "The API key couldn't be saved to the keychain.",
            Self::MissingKey => "Not set up: add an API key",
            Self::Model => "Choose a model first.",
            Self::Offline => "The network is unavailable.",
            Self::Connection => "Couldn't connect to the server. Check the server address.",
            Self::InvalidKey => "The API key is invalid.",
            Self::RateLimit(_) => "Too many requests. Try again later.",
            Self::Server(_) => "The service isn't responding (HTTP %lld).",
            Self::Configuration(_) => "Check the model and server address (HTTP %lld).",
            Self::Rejected(_) => "The service rejected the request (HTTP %lld).",
            Self::Length => "The request was too long.",
            Self::Refused => "The service declined to answer.",
            Self::Response => "The service's response wasn't understood. Check the server address.",
            Self::Storage => "Couldn't prepare classification. Try again.",
            Self::NotEnough(_) => {
                "Only %lld items are in Other or Uncategorized. At least %lld are needed."
            }
            Self::CatalogFull(_) => "You have %lld categories on. Turn some off first.",
            Self::Cancelled => "Cancel",
        };
        let label = crate::localized(key, chinese, false);
        match self {
            Self::Configuration(code) | Self::Server(code) | Self::Rejected(code) => {
                label.replace("%lld", &code.to_string())
            }
            Self::NotEnough(n) => label
                .replace("%1$lld", "5")
                .replace("%2$lld", &n.to_string())
                .replacen("%lld", &n.to_string(), 1)
                .replacen("%lld", "5", 1),
            Self::CatalogFull(n) => label.replace("%lld", &n.to_string()),
            _ => label.to_owned(),
        }
    }
}

impl From<rusqlite::Error> for Failure {
    fn from(_: rusqlite::Error) -> Self {
        Self::Storage
    }
}

enum Purpose {
    Setup,
    Content,
}

pub(super) struct Client {
    purpose: Purpose,
    settings: Settings,
    key: String,
    agent: ureq::Agent,
}

#[derive(Debug)]
pub(super) struct Decision {
    pub choice: String,
    pub confidence: f64,
    pub model: Option<String>,
    pub(super) tokens: Option<u64>,
}

impl Client {
    fn send(&self, path: &str, body: Option<Value>) -> Result<Value, Failure> {
        // A suggestion trial can span multiple calls. Stop when its original key is gone.
        let current = self.settings.provider.key()?.ok_or(Failure::MissingKey)?;
        if self.key != current {
            return Err(Failure::Cancelled);
        }
        if matches!(self.purpose, Purpose::Content)
            && (!super::enabled()
                || Platform::preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, false))
        {
            return Err(Failure::Cancelled);
        }
        let url = format!("{}/{path}", self.settings.url());
        let mut headers = ureq::http::HeaderMap::new();
        let (name, value) = if self.settings.provider == Provider::Anthropic {
            headers.insert(
                "anthropic-version",
                ureq::http::HeaderValue::from_static("2026-10-21"),
            );
            ("x-api-key", ureq::http::HeaderValue::from_str(&self.key))
        } else {
            (
                "authorization",
                ureq::http::HeaderValue::from_str(&format!("Bearer {}", self.key)),
            )
        };
        let mut value = value.map_err(|_| Failure::InvalidKey)?;
        value.set_sensitive(true);
        headers.insert(name, value);
        let mut response = if let Some(data) = body {
            let mut request = self.agent.post(&url);
            request
                .headers_mut()
                .ok_or(Failure::Connection)?
                .extend(headers);
            request.send_json(data)
        } else {
            let mut request = self.agent.get(&url);
            request
                .headers_mut()
                .ok_or(Failure::Connection)?
                .extend(headers);
            request.call()
        }
        .map_err(Failure::transport)?;
        if !response.status().is_success() {
            let retry = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok()?.parse().ok())
                .unwrap_or(30);
            let status = response.status().as_u16();
            let detail = response
                .body_mut()
                .with_config()
                .limit(8192)
                .read_to_string()
                .unwrap_or_default()
                .to_ascii_lowercase();
            return Err(match status {
                401 | 403 => Failure::InvalidKey,
                429 => Failure::RateLimit(retry),
                500.. => Failure::Server(status),
                413 => Failure::Length,
                _ if ["context", "too long", "too many tokens", "maximum length"]
                    .iter()
                    .any(|s| detail.contains(s)) =>
                {
                    Failure::Length
                }
                300..=399 | 404 => Failure::Configuration(status),
                _ if detail.contains("model") => Failure::Configuration(status),
                _ => Failure::Rejected(status),
            });
        }
        // A connection lost while reading a successful response is retryable.
        // Only a completely received, malformed answer consumes the item.
        let bytes = response
            .body_mut()
            .with_config()
            .limit(4 * 1024 * 1024)
            .read_to_vec()
            .map_err(Failure::transport)?;
        serde_json::from_slice(&bytes).map_err(|_| Failure::Response)
    }

    // A compatible endpoint may reflect a credential in a field shown or persisted as a model name.
    fn response_model(&self, response: &Value) -> Option<String> {
        response["model"]
            .as_str()
            .filter(|name| !name.contains(&self.key))
            .map(str::to_owned)
    }

    fn models(&self) -> Result<Vec<String>, Failure> {
        let path = match self.settings.provider {
            Provider::Jev => "v1/models",
            Provider::Anthropic => "models?limit=1000",
            _ => "models",
        };
        let response = self.send(path, None)?;
        let (collection, field) = if response["models"].is_array() {
            ("models", "name")
        } else {
            ("data", "id")
        };
        let mut models: Vec<_> = response[collection]
            .as_array()
            .ok_or(Failure::Response)?
            .iter()
            .filter_map(|item| item[field].as_str())
            .filter(|id| !id.trim().is_empty() && !id.contains(&self.key))
            .map(str::to_owned)
            .collect();
        models.sort();
        models.dedup();
        if models.is_empty() {
            return Err(Failure::Response);
        }
        Ok(models)
    }

    fn test(&self, database: &Path) -> Result<Option<String>, Failure> {
        if !self.settings.provider.general() {
            let state = json!({"name":"wdrop connection test.txt", "kind":"text", "text_excerpt":"Connection test"});
            return self
                .decide(database, &state, &Catalog::default().automatic())
                .map(|result| result.model);
        }
        let response = self.chat("Reply with OK.", None)?;
        if response["model"].is_null()
            && !response["choices"].is_array()
            && !response["content"].is_array()
        {
            return Err(Failure::Response);
        }
        Ok(self.response_model(&response))
    }

    pub fn decide(
        &self,
        database: &Path,
        state: &Value,
        choices: &[(String, String)],
    ) -> Result<Decision, Failure> {
        let model = self.settings.model();
        let response = if self.settings.provider == Provider::Jev {
            let criteria: BTreeMap<_, _> = choices.iter().map(|(k, v)| (k, v)).collect();
            self.send(
                "v1/systemone",
                Some(json!({"model":model, "state":state, "questions": {
                    "category": {"type":"choice", "instructions":QUESTION, "criteria":criteria}
                }})),
            )?
        } else {
            let options: Vec<_> = choices
                .iter()
                .map(|(k, v)| json!({"value":k,"description":v}))
                .collect();
            self.send(
                "decisions",
                Some(
                    json!({"model":model,"input":state.to_string(),"questions":[{
                        "type":"choice","name":"category","instructions":QUESTION,"choices":options
                    }]}),
                ),
            )?
        };
        let mut decision = parse_decision(&response, choices)?;
        decision.model = self.response_model(&response);
        if self.settings.provider == Provider::Jev {
            db::record_usage(database, decision.tokens);
        }
        Ok(decision)
    }

    pub fn chat(
        &self,
        prompt: &str,
        instructions: Option<(&str, Value)>,
    ) -> Result<Value, Failure> {
        let model = self.settings.model();
        if model.is_empty() {
            return Err(Failure::Model);
        }
        let anthropic = self.settings.provider == Provider::Anthropic;
        let user = json!({"role":"user","content":prompt});
        let mut body = json!({"model":model,"messages":[user]});
        if anthropic {
            body["max_tokens"] = json!(64);
        }
        if let Some((system, schema)) = instructions {
            if anthropic {
                body["system"] = json!(system);
                body["max_tokens"] = json!(16000);
                body["output_config"] = json!({"format":{"type":"json_schema", "schema":schema}});
            } else {
                body["messages"] = json!([{"role":"system","content":format!("{system}\nReply with one JSON object matching this schema: {schema}")},user]);
                body["response_format"] = json!({"type":"json_object"});
            }
        }
        let path = if anthropic {
            "messages"
        } else {
            "chat/completions"
        };
        let response = self.send(path, Some(body))?;
        if response["stop_reason"] == "refusal"
            || !response["choices"][0]["message"]["refusal"].is_null()
        {
            return Err(Failure::Refused);
        }
        Ok(response)
    }
}

fn parse_decision(response: &Value, choices: &[(String, String)]) -> Result<Decision, Failure> {
    let answers = &response["answers"];
    let answer = match answers.as_array() {
        Some(list) => list
            .iter()
            .find(|item| item["name"] == "category")
            .or_else(|| list.first())
            .ok_or(Failure::Response)?,
        None => &answers["category"],
    };
    if answer["type"] == "refusal" {
        return Err(Failure::Refused);
    }
    let choice = answer["choice"].as_str().ok_or(Failure::Response)?;
    let confidence = answer["confidence"].as_f64().unwrap_or(0.);
    if answer["type"] != "choice"
        || !choices.iter().any(|(k, _)| k == choice)
        || !(0.0..=1.0).contains(&confidence)
    {
        return Err(Failure::Response);
    }
    Ok(Decision {
        choice: choice.to_owned(),
        confidence,
        model: None,
        tokens: response["usage"]["input_tokens"].as_u64(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_answers_must_use_the_current_automatic_catalog() {
        let mut catalog: Catalog = serde_json::from_value(json!({
            "custom":[{"key":"custom_demo","name":"示例","description":"Examples","isEnabled":true}],
            "disabled":["media"],"renamed":{"resume":"CV"}
        })).unwrap();
        assert_eq!(catalog.name("resume", true), "CV");
        assert_eq!(catalog.name("custom_demo", false), "示例");
        assert!(catalog.selectable().contains(&"photo".to_string()));
        assert_eq!(
            catalog.add("Second", "New examples", "demo").as_deref(),
            Some("custom_demo_2")
        );
        let choices = catalog.automatic();
        assert_eq!(choices.last().unwrap().0, "other");
        let jev = json!({"answers":{"category":{"type":"choice","choice":"custom_demo","confidence":0.9}},"usage":{"input_tokens":32}});
        assert_eq!(parse_decision(&jev, &choices).unwrap().tokens, Some(32));
        for choice in ["photo", "media", "unknown"] {
            let response = json!({"answers":[{"type":"choice","choice":choice,"confidence":1.0}]});
            assert!(matches!(
                parse_decision(&response, &choices),
                Err(Failure::Response)
            ));
        }
        let response = json!({"answers":[{"type":"refusal"},{"name":"category","type":"choice","choice":"resume"}]});
        assert_eq!(
            parse_decision(&response, &choices).unwrap().choice,
            "resume"
        );
    }
}

#[cfg(test)]
mod credential_tests;

#[cfg(all(test, feature = "native-smoke", target_os = "macos"))]
mod queue_tests;
