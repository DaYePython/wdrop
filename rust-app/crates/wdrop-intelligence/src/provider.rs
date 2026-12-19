use crate::Catalog;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, time::Duration};
use url::Url;
use wdrop_domain::ClassificationDecision;
use wdrop_persistence::ClassificationStore;

pub const QUESTION: &str =
    "A user saved this item in wdrop. Which category best describes its content?";

const ANTHROPIC_VERSION: &str = "2026-10-21";
const REFUSAL_FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
const CURRENT_CLAUDE_MODELS: [&str; 4] = [
    "claude-fable-5-1",
    "claude-opus-5-5",
    "claude-opus-5",
    "claude-sonnet-5-5",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Provider {
    Jev,
    Decisions,
    Anthropic,
    Chat,
    Responses,
    ResponsesClassifier,
}

impl Provider {
    pub fn selected(general: bool, value: &str) -> Self {
        match (general, value) {
            (true, "responses") => Self::Responses,
            (false, "responses") => Self::ResponsesClassifier,
            (false, "openAI") => Self::Decisions,
            (false, _) => Self::Jev,
            (true, "openAI") => Self::Chat,
            (true, _) => Self::Anthropic,
        }
    }

    pub const fn general(self) -> bool {
        matches!(self, Self::Anthropic | Self::Chat | Self::Responses)
    }

    pub const fn responses(self) -> bool {
        matches!(self, Self::Responses | Self::ResponsesClassifier)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Jev => "TypeSafe Jev",
            Self::Decisions => "OpenAI Decisions API",
            Self::Anthropic => "Anthropic API",
            Self::Chat => "OpenAI Chat Completions",
            Self::Responses | Self::ResponsesClassifier => "OpenAI Responses",
        }
    }

    pub const fn account(self) -> &'static str {
        match self {
            Self::Jev => "typeSafe",
            Self::Decisions => "openAI",
            Self::Anthropic => "generalModel.anthropic",
            Self::Chat => "generalModel.openAI",
            Self::Responses => "generalModel.responses",
            Self::ResponsesClassifier => "classification.responses",
        }
    }

    pub const fn preference_value(self) -> &'static str {
        match self {
            Self::Jev => "typeSafe",
            Self::Decisions | Self::Chat => "openAI",
            Self::Anthropic => "anthropic",
            Self::Responses | Self::ResponsesClassifier => "responses",
        }
    }

    pub const fn default_url(self) -> &'static str {
        match self {
            Self::Jev => "https://api.typesafe.ai",
            Self::Anthropic => "https://api.anthropic.com/v1",
            _ => "https://api.openai.com/v1",
        }
    }

    pub const fn default_model(self) -> &'static str {
        match self {
            Self::Jev => "jev-latest",
            Self::Decisions => "gpt-6-luna",
            Self::Anthropic => "claude-opus-5-5",
            Self::Chat | Self::Responses | Self::ResponsesClassifier => "",
        }
    }

    pub const fn fields(self) -> &'static str {
        match self {
            Self::Jev => "classification.serviceSettings.typeSafe",
            Self::Decisions => "classification.serviceSettings.openAI",
            Self::Anthropic => "generalModel.serviceSettings.anthropic",
            Self::Chat => "generalModel.serviceSettings.openAI",
            Self::Responses => "generalModel.serviceSettings.responses",
            Self::ResponsesClassifier => "classification.serviceSettings.responses",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub provider: Provider,
    pub model: String,
    pub url: String,
}

impl Settings {
    pub fn load(provider: Provider, model: String, url: String) -> Self {
        Self {
            provider,
            model,
            url,
        }
    }

    pub fn model(&self) -> &str {
        if self.model.trim().is_empty() {
            self.provider.default_model()
        } else {
            self.model.trim()
        }
    }

    pub fn url(&self) -> &str {
        if self.url.trim().is_empty() {
            self.provider.default_url()
        } else {
            self.url.trim().trim_end_matches('/')
        }
    }

    pub fn valid(&self) -> bool {
        self.endpoint().is_some()
    }

    pub fn uses_local_http(&self) -> bool {
        self.endpoint().is_some_and(|url| url.scheme() == "http")
    }

    fn endpoint(&self) -> Option<Url> {
        let mut url = Url::parse(self.url()).ok()?;
        if url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return None;
        }
        let local = matches!(url.host(), Some(url::Host::Ipv4(ip)) if ip.is_loopback())
            || matches!(url.host(), Some(url::Host::Ipv6(ip)) if ip.is_loopback());
        let compatible = self.provider.responses() || self.provider == Provider::Chat;
        if url.scheme() != "https"
            && !(url.scheme() == "http"
                && local
                && compatible
                && url.port().is_some_and(|port| port > 0))
        {
            return None;
        }
        if url.path() == "/" && (self.provider.responses() || (local && compatible)) {
            url.set_path("/v1");
        }
        Some(url)
    }

    pub fn connect(&self, key: &str) -> Result<Client, Failure> {
        self.connect_with_agent(key, None)
    }

    pub fn connect_with_agent(
        &self,
        key: &str,
        custom_agent: Option<ureq::Agent>,
    ) -> Result<Client, Failure> {
        let endpoint = self.endpoint().ok_or(Failure::Connection)?;
        if key.trim().is_empty() {
            return Err(Failure::MissingKey);
        }
        let agent = match custom_agent {
            Some(agent) => agent,
            None => {
                let timeout = if self.provider.general() || self.provider.responses() {
                    120
                } else {
                    30
                };
                let builder = ureq::Agent::config_builder();
                let builder = if endpoint.scheme() == "http" {
                    builder.proxy(None)
                } else {
                    builder.https_only(true)
                };
                builder
                    .max_redirects(0)
                    .http_status_as_error(false)
                    .timeout_global(Some(Duration::from_secs(timeout)))
                    .build()
                    .into()
            }
        };
        Ok(Client {
            settings: self.clone(),
            endpoint,
            key: key.trim().to_owned(),
            agent,
        })
    }

    pub fn test(&self, database: &Path, key: &str) -> Result<Option<String>, Failure> {
        self.connect(key)?.test_connection(database)
    }

    pub fn models(&self, _database: &Path, key: &str) -> Result<Vec<String>, Failure> {
        self.connect(key)?.models()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Keychain,
    KeychainSave,
    MissingKey,
    Model,
    Connection,
    Offline,
    InvalidKey,
    RateLimit(u64),
    RateLimitedWithoutDelay,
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
    pub fn item_error(self) -> bool {
        matches!(
            self,
            Self::Length | Self::Rejected(_) | Self::Refused | Self::Response
        )
    }

    pub fn retryable_or_ambiguous(self) -> bool {
        matches!(
            self,
            Self::Server(_)
                | Self::Configuration(_)
                | Self::Connection
                | Self::RateLimit(_)
                | Self::RateLimitedWithoutDelay
        )
    }

    pub fn message(self, chinese: bool) -> String {
        if chinese {
            return match self {
                Self::Keychain => "无法访问系统凭据存储。".into(),
                Self::KeychainSave => "无法把 API Key 保存到钥匙串。".into(),
                Self::MissingKey => "尚未配置，请添加 API Key。".into(),
                Self::Model => "请先选择模型。".into(),
                Self::Offline => "网络不可用。".into(),
                Self::Connection => "无法连接服务器，请检查服务器地址。".into(),
                Self::InvalidKey => "API Key 无效。".into(),
                Self::RateLimit(_) | Self::RateLimitedWithoutDelay => {
                    "请求过于频繁，请稍后再试。".into()
                }
                Self::Server(code) => format!("服务未响应（HTTP {code}）。"),
                Self::Configuration(code) => format!("请检查模型和服务器地址（HTTP {code}）。"),
                Self::Rejected(code) => format!("服务拒绝了请求（HTTP {code}）。"),
                Self::Length => "请求过长。".into(),
                Self::Refused => "服务拒绝回答。".into(),
                Self::Response => "无法解析服务响应，请检查服务器地址。".into(),
                Self::Storage => "无法准备分类，请重试。".into(),
                Self::NotEnough(count) => {
                    format!("“其他”和“未分类”中只有 {count} 个条目，至少需要 5 个。")
                }
                Self::CatalogFull(count) => format!("已启用 {count} 个类目，请先停用一些。"),
                Self::Cancelled => "取消".into(),
            };
        }
        match self {
            Self::Keychain => "Couldn't access the credential store.".into(),
            Self::KeychainSave => "The API key couldn't be saved to the keychain.".into(),
            Self::MissingKey => "Not set up: add an API key".into(),
            Self::Model => "Choose a model first.".into(),
            Self::Offline => "The network is unavailable.".into(),
            Self::Connection => "Couldn't connect to the server. Check the server address.".into(),
            Self::InvalidKey => "The API key is invalid.".into(),
            Self::RateLimit(_) | Self::RateLimitedWithoutDelay => {
                "Too many requests. Try again later.".into()
            }
            Self::Server(code) => format!("The service isn't responding (HTTP {code})."),
            Self::Configuration(code) => {
                format!("Check the model and server address (HTTP {code}).")
            }
            Self::Rejected(code) => format!("The service rejected the request (HTTP {code})."),
            Self::Length => "The request was too long.".into(),
            Self::Refused => "The service declined to answer.".into(),
            Self::Response => {
                "The service's response wasn't understood. Check the server address.".into()
            }
            Self::Storage => "Couldn't prepare classification. Try again.".into(),
            Self::NotEnough(count) => {
                format!("Only {count} items are in Other or Uncategorized. At least 5 are needed.")
            }
            Self::CatalogFull(count) => {
                format!("You have {count} categories on. Turn some off first.")
            }
            Self::Cancelled => "Cancel".into(),
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message(false))
    }
}

impl std::error::Error for Failure {}

#[derive(Clone, Debug)]
pub struct Decision {
    pub choice: String,
    pub confidence: f64,
    pub model: Option<String>,
    pub tokens: Option<u64>,
}

impl Decision {
    pub fn into_domain(self) -> ClassificationDecision {
        ClassificationDecision {
            choice: self.choice,
            confidence: self.confidence,
            model: self.model,
            tokens: self.tokens,
        }
    }
}

#[derive(Clone)]
pub struct Client {
    settings: Settings,
    endpoint: Url,
    key: String,
    agent: ureq::Agent,
}

impl Client {
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    fn uses_current_claude_features(&self) -> bool {
        self.settings.provider == Provider::Anthropic
            && self.settings.url() == Provider::Anthropic.default_url()
            && CURRENT_CLAUDE_MODELS.contains(&self.settings.model())
    }

    fn send(
        &self,
        path: &str,
        body: Option<Value>,
        extra_headers: &[(&'static str, &'static str)],
    ) -> Result<Value, Failure> {
        let bytes = self.send_bytes(path, body, extra_headers)?;
        serde_json::from_slice(&bytes).map_err(|_| Failure::Response)
    }

    fn send_bytes(
        &self,
        path: &str,
        body: Option<Value>,
        extra_headers: &[(&'static str, &'static str)],
    ) -> Result<Vec<u8>, Failure> {
        let url = format!("{}/{path}", self.endpoint.as_str().trim_end_matches('/'));
        let mut headers = ureq::http::HeaderMap::new();
        headers.insert(
            "content-type",
            ureq::http::HeaderValue::from_static("application/json"),
        );
        let (name, value) = if self.settings.provider == Provider::Anthropic {
            headers.insert(
                "anthropic-version",
                ureq::http::HeaderValue::from_static(ANTHROPIC_VERSION),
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
        for &(h_name, h_val) in extra_headers {
            headers.insert(h_name, ureq::http::HeaderValue::from_static(h_val));
        }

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
                .and_then(|value| value.to_str().ok()?.trim().parse::<f64>().ok())
                .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
                .map(|seconds| seconds.ceil() as u64);
            let status = response.status().as_u16();
            use std::io::Read;
            let mut prefix = Vec::new();
            let _ = response
                .body_mut()
                .as_reader()
                .take(2000)
                .read_to_end(&mut prefix);
            let detail = String::from_utf8_lossy(&prefix).to_ascii_lowercase();
            return Err(match status {
                401 | 403 => Failure::InvalidKey,
                429 => retry.map_or(Failure::RateLimitedWithoutDelay, Failure::RateLimit),
                500.. => Failure::Server(status),
                413 => Failure::Length,
                _ if ["context", "too long", "too many tokens", "maximum length"]
                    .iter()
                    .any(|value| detail.contains(value)) =>
                {
                    Failure::Length
                }
                300..=399 | 404 => Failure::Configuration(status),
                _ if detail.contains("model") => Failure::Configuration(status),
                _ => Failure::Rejected(status),
            });
        }
        response
            .body_mut()
            .with_config()
            .limit(4 * 1024 * 1024)
            .read_to_vec()
            .map_err(Failure::transport)
    }

    fn response_model(&self, response: &Value) -> Option<String> {
        response["model"]
            .as_str()
            .filter(|name| !name.contains(&self.key))
            .map(str::to_owned)
    }

    pub fn models(&self) -> Result<Vec<String>, Failure> {
        let path = match self.settings.provider {
            Provider::Jev => "v1/models",
            Provider::Anthropic => "models?limit=1000",
            _ => "models",
        };
        let response = self.send(path, None, &[])?;
        let legacy = matches!(self.settings.provider, Provider::Jev | Provider::Decisions);
        let (collection, field) = if legacy && !response["models"].is_null() {
            ("models", "name")
        } else if legacy && response.is_object() && response["data"].is_null() {
            return Ok(Vec::new());
        } else {
            ("data", "id")
        };
        let mut models: Vec<_> = response[collection]
            .as_array()
            .ok_or(Failure::Response)?
            .iter()
            .map(|item| item[field].as_str().ok_or(Failure::Response))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|id| !id.trim().is_empty() && !id.contains(&self.key))
            .map(str::to_owned)
            .collect();
        models.sort();
        models.dedup();
        Ok(models)
    }

    pub fn test_connection(&self, database: &Path) -> Result<Option<String>, Failure> {
        self.test_connection_with_catalog(database, &Catalog::default())
    }

    pub fn test_connection_with_catalog(
        &self,
        database: &Path,
        catalog: &Catalog,
    ) -> Result<Option<String>, Failure> {
        if !self.settings.provider.general() {
            let state = json!({
                "name": "wdrop connection test.txt",
                "kind": "text",
                "text_excerpt": "Connection test"
            });
            return self
                .decide(database, &state, &catalog.automatic())
                .map(|result| result.model);
        }
        if self.settings.provider == Provider::Responses {
            let (response, _) = self.responses_request("Reply with OK.", None)?;
            return Ok(self.response_model(&response));
        }
        let bytes = self.chat_bytes("Reply with OK.", None)?;
        Ok(serde_json::from_slice(&bytes)
            .ok()
            .and_then(|response| self.response_model(&response)))
    }

    pub fn decide(
        &self,
        database: &Path,
        state: &Value,
        choices: &[(String, String)],
    ) -> Result<Decision, Failure> {
        if self.settings.provider == Provider::ResponsesClassifier {
            return self.classify_response(state, choices);
        }
        if self.settings.provider.general() {
            return Err(Failure::Configuration(400));
        }
        let model = self.settings.model();
        let response = if self.settings.provider == Provider::Jev {
            let criteria: BTreeMap<_, _> =
                choices.iter().map(|(key, value)| (key, value)).collect();
            self.send(
                "v1/systemone",
                Some(json!({"model": model, "state": state, "questions": {
                    "category": {"type": "choice", "instructions": QUESTION, "criteria": criteria}
                }})),
                &[],
            )?
        } else {
            let options: Vec<_> = choices
                .iter()
                .map(|(key, value)| json!({"value": key, "description": value}))
                .collect();
            self.send(
                "decisions",
                Some(json!({
                    "model": model,
                    "input": state.to_string(),
                    "questions": [{
                        "type": "choice",
                        "name": "category",
                        "instructions": QUESTION,
                        "choices": options
                    }]
                })),
                &[],
            )?
        };
        let mut decision = parse_decision(self.settings.provider, &response, choices)?;
        decision.model = decision.model.filter(|model| !model.contains(&self.key));
        if crate::usage::tracks_usage(self.settings.provider)
            && !database.as_os_str().is_empty()
            && let Ok(store) = ClassificationStore::open(database)
        {
            store.record_usage(decision.tokens);
        }
        Ok(decision)
    }

    pub fn decide_domain(
        &self,
        database: &Path,
        state: &Value,
        choices: &[(String, String)],
    ) -> Result<ClassificationDecision, Failure> {
        self.decide(database, state, choices)
            .map(Decision::into_domain)
    }

    pub fn chat(
        &self,
        prompt: &str,
        instructions: Option<(&str, Value)>,
    ) -> Result<Value, Failure> {
        if self.settings.provider.responses() {
            return self
                .responses_request(prompt, instructions)
                .map(|(response, _)| response);
        }
        let bytes = self.chat_bytes(prompt, instructions)?;
        let response: Value = serde_json::from_slice(&bytes).map_err(|_| Failure::Response)?;
        if self.settings.provider == Provider::Anthropic {
            if !response["stop_reason"].is_null() && !response["stop_reason"].is_string() {
                return Err(Failure::Response);
            }
            if response["stop_reason"] == "refusal" {
                return Err(Failure::Refused);
            }
        } else if let Some(choices) = response["choices"].as_array() {
            for choice in choices {
                let message = &choice["message"];
                if !message.is_object()
                    || ["content", "refusal"]
                        .iter()
                        .any(|field| !message[*field].is_null() && !message[*field].is_string())
                {
                    return Err(Failure::Response);
                }
            }
            if response["choices"][0]["message"]["refusal"].is_string() {
                return Err(Failure::Refused);
            }
        }
        Ok(response)
    }

    fn chat_bytes(
        &self,
        prompt: &str,
        instructions: Option<(&str, Value)>,
    ) -> Result<Vec<u8>, Failure> {
        let model = self.settings.model();
        if model.is_empty() {
            return Err(Failure::Model);
        }
        let anthropic = self.settings.provider == Provider::Anthropic;
        let user = json!({"role": "user", "content": prompt});
        let mut body = json!({"model": model, "messages": [user]});
        let mut extra_headers: Vec<(&'static str, &'static str)> = Vec::new();
        if anthropic {
            body["max_tokens"] = json!(64);
        }
        if let Some((system, schema)) = instructions {
            if anthropic {
                body["system"] = json!(system);
                body["max_tokens"] = json!(16_000);
                let mut output_config = json!({
                    "format": {
                        "type": "json_schema",
                        "schema": schema
                    }
                });
                if self.uses_current_claude_features() {
                    output_config["effort"] = json!("medium");
                    body["fallbacks"] = json!("default");
                    extra_headers.push(("anthropic-beta", REFUSAL_FALLBACK_BETA));
                }
                body["output_config"] = output_config;
            } else {
                body["messages"] = json!([
                    {
                        "role": "system",
                        "content": json_instructions(system, &schema)
                    },
                    user
                ]);
                body["response_format"] = json!({"type": "json_object"});
            }
        }
        let path = if anthropic {
            "messages"
        } else {
            "chat/completions"
        };
        self.send_bytes(path, Some(body), &extra_headers)
    }

    /// Generates structured JSON text according to `schema` and validates non-empty text output.
    pub fn generate_json(
        &self,
        system: &str,
        prompt: &str,
        schema: Value,
    ) -> Result<String, Failure> {
        if self.settings.provider.responses() {
            return self
                .responses_request(prompt, Some((system, schema)))
                .map(|(_, text)| text);
        }
        let response = self.chat(prompt, Some((system, schema)))?;
        let text = if self.settings.provider == Provider::Anthropic {
            let blocks = response["content"].as_array().ok_or(Failure::Response)?;
            if blocks.iter().any(|block| {
                !block["type"].is_string()
                    || (!block["text"].is_null() && !block["text"].is_string())
            }) {
                return Err(Failure::Response);
            }
            blocks
                .iter()
                .filter(|v| v["type"] == "text")
                .filter_map(|v| v["text"].as_str())
                .collect::<String>()
        } else {
            response["choices"][0]["message"]["content"]
                .as_str()
                .ok_or(Failure::Response)?
                .to_owned()
        };
        if text.trim().is_empty() {
            return Err(Failure::Response);
        }
        Ok(text)
    }
}

mod responses;

fn json_instructions(system: &str, schema: &Value) -> String {
    format!("{system}\n\nReply with one JSON object that matches this JSON Schema:\n{schema}")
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
}

#[derive(Deserialize)]
struct DecisionResponse {
    model: Option<String>,
    answers: Answers,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Answers {
    Named(BTreeMap<String, Answer>),
    Ordered(Vec<Answer>),
}

#[derive(Deserialize)]
struct Answer {
    #[serde(rename = "type")]
    kind: String,
    name: Option<String>,
    choice: Option<String>,
    confidence: Option<f64>,
}

#[derive(Deserialize)]
struct Usage {
    input_tokens: Option<u64>,
}

fn parse_decision(
    provider: Provider,
    response: &Value,
    choices: &[(String, String)],
) -> Result<Decision, Failure> {
    let response = DecisionResponse::deserialize(response).map_err(|_| Failure::Response)?;
    let answer = match (provider, &response.answers) {
        (Provider::Decisions, Answers::Ordered(answers)) => answers
            .iter()
            .find(|item| item.name.as_deref() == Some("category"))
            .or_else(|| answers.first()),
        (Provider::Jev, Answers::Named(answers)) => answers.get("category"),
        _ => None,
    }
    .ok_or(Failure::Response)?;
    if answer.kind == "refusal" {
        return Err(Failure::Refused);
    }
    let choice = answer.choice.as_deref().ok_or(Failure::Response)?;
    let confidence = answer.confidence.unwrap_or_default();
    if answer.kind != "choice"
        || !choices.iter().any(|(key, _)| key == choice)
        || !(0.0..=1.0).contains(&confidence)
    {
        return Err(Failure::Response);
    }
    Ok(Decision {
        choice: choice.to_owned(),
        confidence,
        model: response.model,
        tokens: response.usage.and_then(|usage| usage.input_tokens),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use ureq::{
        Body, SendBody,
        http::{Request, Response},
        middleware::MiddlewareNext,
    };

    #[test]
    fn compatible_chat_uses_the_configured_path_and_synthetic_connection_test() {
        let agent = ureq::Agent::config_builder()
            .middleware(|request: Request<SendBody>, _: MiddlewareNext| {
                assert_eq!(request.headers()["content-type"], "application/json");
                assert_eq!(request.headers()["authorization"], "Bearer fixture-key");
                let result = match request.uri().path() {
                    "/gateway/v1/models" => json!({"data": [{"id":"second"}, {"id":"first"}]}),
                    "/gateway/v1/chat/completions" => {
                        let body: Value = serde_json::from_reader(request.into_body().into_reader()).unwrap();
                        assert_eq!(body, json!({"model":"first", "messages":[{"role":"user", "content":"Reply with OK."}]}));
                        json!({"model":"served-model"})
                    }
                    path => panic!("意外的请求路径 {path}"),
                };
                Ok(Response::new(Body::builder().data(result.to_string())))
            }).build();
        let client = Settings::load(
            Provider::Chat,
            "first".into(),
            "https://service.invalid/gateway/v1/".into(),
        )
        .connect_with_agent("fixture-key", Some(agent.into()))
        .unwrap();
        assert_eq!(client.models().unwrap(), ["first", "second"]);
        assert_eq!(
            client.test_connection(Path::new("")).unwrap().as_deref(),
            Some("served-model")
        );
    }

    #[test]
    fn model_listing_rejects_malformed_entries_and_uses_anthropic_headers() {
        let agent = ureq::Agent::config_builder()
            .middleware(|request: Request<SendBody>, _: MiddlewareNext| {
                assert_eq!(request.uri().query(), Some("limit=1000"));
                assert_eq!(request.headers()["anthropic-version"], ANTHROPIC_VERSION);
                assert_eq!(request.headers()["x-api-key"], "fixture-key");
                assert!(!request.headers().contains_key("authorization"));
                Ok(Response::new(Body::builder().data(
                    json!({"data": [{"id":"valid"}, {"id":5}]}).to_string(),
                )))
            })
            .build();
        let client = Settings::load(Provider::Anthropic, String::new(), String::new())
            .connect_with_agent("fixture-key", Some(agent.into()))
            .unwrap();
        assert_eq!(client.models(), Err(Failure::Response));
    }

    #[test]
    fn host_resolution_and_large_error_bodies_follow_swift_queue_rules() {
        assert_eq!(
            Failure::transport(ureq::Error::HostNotFound),
            Failure::Connection
        );
        for (prefix, expected) in [
            ("Unknown model", Failure::Configuration(400)),
            ("Too many tokens", Failure::Length),
        ] {
            let agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .middleware(move |_: Request<SendBody>, _: MiddlewareNext| {
                    Ok(Response::builder()
                        .status(400)
                        .body(Body::builder().data(format!("{prefix}{}", " ".repeat(9000))))
                        .unwrap())
                })
                .build();
            let client = Settings::load(Provider::Jev, String::new(), String::new())
                .connect_with_agent("fixture-key", Some(agent.into()))
                .unwrap();
            assert_eq!(client.models(), Err(expected));
        }
    }

    #[test]
    fn connection_probe_does_not_require_a_generation_payload() {
        for body in ["", "{}", r#"{"model":null}"#, r#"{"model":"fixture-key"}"#] {
            let agent = ureq::Agent::config_builder()
                .middleware(move |_: Request<SendBody>, _: MiddlewareNext| {
                    Ok(Response::new(Body::builder().data(body)))
                })
                .build();
            let client = Settings::load(Provider::Chat, "model".into(), String::new())
                .connect_with_agent("fixture-key", Some(agent.into()))
                .unwrap();
            assert_eq!(client.test_connection(Path::new("")), Ok(None));
            assert_eq!(
                client.generate_json("rules", "items", json!({})),
                Err(Failure::Response)
            );
        }
    }

    #[test]
    fn chat_distinguishes_refusals_from_invalid_message_fields() {
        for (choices, expected) in [
            (json!([{"message":{"refusal":"no"}}]), Failure::Refused),
            (json!([{"message":{"refusal":false}}]), Failure::Response),
            (
                json!([{"message":{"content":"{}"}}, {"message":null}]),
                Failure::Response,
            ),
        ] {
            let agent = ureq::Agent::config_builder()
                .middleware(move |_: Request<SendBody>, _: MiddlewareNext| {
                    Ok(Response::new(
                        Body::builder().data(json!({"choices":choices}).to_string()),
                    ))
                })
                .build();
            let client = Settings::load(Provider::Chat, "model".into(), String::new())
                .connect_with_agent("fixture-key", Some(agent.into()))
                .unwrap();
            assert_eq!(
                client.generate_json("rules", "items", json!({})),
                Err(expected)
            );
        }
    }

    #[test]
    fn decisions_validate_the_entire_envelope_before_using_a_choice() {
        let choices = vec![("other".to_owned(), "Other".to_owned())];
        let answer = json!({"type":"choice","choice":"other"});
        for response in [
            json!({"answers":[answer], "model":3}),
            json!({"answers":[answer], "usage":{"input_tokens":"2"}}),
            json!({"answers":[answer, {"type":"choice", "name":false}]}),
            json!({"answers":[answer, {}]}),
        ] {
            assert!(matches!(
                parse_decision(Provider::Decisions, &response, &choices),
                Err(Failure::Response)
            ));
        }
        let response = json!({"model":"served", "answers":{"category":answer}});
        let decision = parse_decision(Provider::Jev, &response, &choices).unwrap();
        assert_eq!(decision.model.as_deref(), Some("served"));
        assert_eq!(decision.confidence, 0.0);
        assert_eq!(decision.tokens, None);
    }

    #[test]
    fn decisions_use_the_named_answer_and_provider_envelope() {
        let choices = vec![("invoice_receipt".to_owned(), "Receipts".to_owned())];
        let response = json!({
            "answers": [{"type":"choice", "name":"other", "choice":"invalid"},
                {"type":"choice", "name":"category", "choice":"invoice_receipt", "confidence":1}],
            "usage":{"input_tokens":581,"input_tokens_details":{"cached_tokens":0}}
        });
        let decision = parse_decision(Provider::Decisions, &response, &choices).unwrap();
        assert_eq!(decision.tokens, Some(581));
        assert_eq!(decision.choice, "invoice_receipt");
        assert!(matches!(
            parse_decision(Provider::Jev, &response, &choices),
            Err(Failure::Response)
        ));
    }

    #[test]
    fn connection_test_uses_current_catalog_and_records_jev_usage() {
        use ureq::http::{Request, Response};
        use ureq::middleware::MiddlewareNext;
        use ureq::{Body, SendBody};

        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("wdrop.sqlite");
        let _writer = wdrop_persistence::DatabaseWriter::open(&database).unwrap();
        let mut catalog = Catalog::default();
        catalog.toggle("resume");
        catalog.add("食谱", "Recipes", "Recipes").unwrap();
        let agent = ureq::Agent::config_builder()
            .middleware(|request: Request<SendBody>, _: MiddlewareNext| {
                assert_eq!(request.uri().path(), "/v1/systemone");
                let body: Value =
                    serde_json::from_reader(request.into_body().into_reader()).unwrap();
                let criteria = &body["questions"]["category"]["criteria"];
                assert_eq!(criteria["custom_recipes"], "Recipes");
                assert!(criteria.get("resume").is_none());
                let reply = json!({
                    "model": "jev-test",
                    "answers": {"category": {"type": "choice", "choice": "custom_recipes"}},
                    "usage": {"input_tokens": 42}
                });
                Ok(Response::new(Body::builder().data(reply.to_string())))
            })
            .build();
        let client = Settings::load(Provider::Jev, String::new(), String::new())
            .connect_with_agent("fixture-key", Some(agent.into()))
            .unwrap();
        let model = client
            .test_connection_with_catalog(&database, &catalog)
            .unwrap();
        assert_eq!(model.as_deref(), Some("jev-test"));
        let store = ClassificationStore::open_read_only(&database).unwrap();
        let usage = store.usage().unwrap();
        assert_eq!((usage.requests, usage.input_tokens), (1, 42));
    }

    #[test]
    fn provider_answers_must_use_the_current_automatic_catalog() {
        let catalog: Catalog = serde_json::from_value(json!({
            "custom": [{"key": "custom_demo", "name": "示例", "description": "Examples", "isEnabled": true}],
            "disabled": ["media"],
            "renamed": {"resume": "CV"}
        }))
        .unwrap();
        let choices = catalog.automatic();
        let jev = json!({
            "answers": {"category": {"type": "choice", "choice": "custom_demo", "confidence": 0.9}},
            "usage": {"input_tokens": 32}
        });
        assert_eq!(
            parse_decision(Provider::Jev, &jev, &choices)
                .unwrap()
                .tokens,
            Some(32)
        );
        for choice in ["photo", "media", "unknown"] {
            let response = json!({
                "answers": [{"type": "choice", "choice": choice, "confidence": 1.0}]
            });
            assert!(matches!(
                parse_decision(Provider::Decisions, &response, &choices),
                Err(Failure::Response)
            ));
        }
    }

    #[test]
    fn anthropic_claude_5_sends_refusal_fallback_beta_and_skips_on_custom_gateways() {
        let captured = Arc::new(Mutex::new(Vec::new()));
        let log = captured.clone();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .middleware(move |req: Request<SendBody>, _: MiddlewareNext| {
                let beta = req
                    .headers()
                    .get("anthropic-beta")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned);
                let body: Value = serde_json::from_reader(req.into_body().into_reader()).unwrap();
                log.lock().unwrap().push((beta, body));
                Ok(Response::new(
                    Body::builder().data(
                        json!({
                            "model": "claude-opus-5-5",
                            "stop_reason": "end_turn",
                            "content": [
                                {"type": "thinking", "thinking": "internal"},
                                {"type": "text", "text": "{\"candidates\":[]}"}
                            ]
                        })
                        .to_string(),
                    ),
                ))
            })
            .build()
            .into();

        // 1. Official Anthropic base URL + claude-opus-5-5 includes beta header, effort, fallbacks
        let official = Settings::load(Provider::Anthropic, String::new(), String::new())
            .connect_with_agent("sk-ant-test", Some(agent.clone()))
            .unwrap();
        let text = official
            .generate_json("sys", "user", json!({"type": "object"}))
            .unwrap();
        assert_eq!(text, "{\"candidates\":[]}");

        // 2. Custom compatible gateway skips beta header, effort, and fallbacks
        let gateway = Settings::load(
            Provider::Anthropic,
            "claude-opus-5-5".into(),
            "https://gateway.example.com/v1".into(),
        )
        .connect_with_agent("sk-ant-test", Some(agent))
        .unwrap();
        let _ = gateway
            .generate_json("sys", "user", json!({"type": "object"}))
            .unwrap();

        let calls = captured.lock().unwrap();
        assert_eq!(
            calls[0].0.as_deref(),
            Some("server-side-fallback-2026-07-01")
        );
        assert_eq!(calls[0].1["fallbacks"], "default");
        assert_eq!(calls[0].1["output_config"]["effort"], "medium");

        assert!(calls[1].0.is_none());
        assert!(calls[1].1.get("fallbacks").is_none());
        assert!(calls[1].1["output_config"].get("effort").is_none());
    }
}
