use super::super::credentials::in_fixture_process;
use super::*;
use std::io::Read;
use ureq::{
    Body, SendBody,
    http::{Request, Response},
    middleware::MiddlewareNext,
};

struct SavedKey(Provider);

impl Drop for SavedKey {
    fn drop(&mut self) {
        let _ = self.0.store(None);
    }
}

#[test]
fn connection_tests_use_only_the_replacement_key_and_redact_request_diagnostics() {
    if !in_fixture_process() {
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("wdrop.sqlite");
    wdrop_persistence::DatabaseWriter::open(&database).unwrap();
    for (provider, endpoint) in [
        (Provider::Jev, "/v1/systemone"),
        (Provider::Decisions, "/decisions"),
        (Provider::Anthropic, "/messages"),
        (Provider::Chat, "/chat/completions"),
    ] {
        let settings = Settings {
            provider,
            model: "demo-model".into(),
            url: "https://fixture.invalid".into(),
        };
        let _cleanup = SavedKey(provider);
        assert!(matches!(settings.connect(), Err(Failure::MissingKey)));
        provider.store(Some("old-fixture")).unwrap();
        let key = format!("replacement-{}", uuid::Uuid::new_v4());
        provider.store(Some(&key)).unwrap();
        let mut client = settings.client(Purpose::Setup).unwrap();
        let echoed = key.clone();
        client.agent = ureq::Agent::config_builder().middleware(
            move |request: Request<SendBody>, _: MiddlewareNext| {
                let (parts, body) = request.into_parts();
                if parts.method == "GET" {
                    let list = json!({"data":[{"id":format!("echo-{key}")},{"id":"safe-model"}]});
                    return Ok(Response::new(Body::builder().data(list.to_string())));
                }
                assert_eq!(parts.uri.path(), endpoint);
                let mut json = String::new();
                body.into_reader().read_to_string(&mut json).unwrap();
                assert!(!json.contains(&key));
                assert!(!format!("{parts:?}").contains(&key));
                let headers = parts.headers;
                if provider == Provider::Anthropic {
                    assert!(headers["x-api-key"] == key);
                } else {
                    assert!(headers["authorization"] == format!("Bearer {key}"));
                }
                let response = json!({"model":format!("server-{key}"), "answers":{"category":{"choice":"other","type":"choice"}}});
                Ok(Response::new(Body::builder().data(response.to_string())))
            }).build().into();
        let status = client.test(&database).unwrap();
        assert!(!status.as_deref().unwrap_or_default().contains(&echoed));
        let names = client.models().unwrap();
        assert!(!names.iter().any(|name| name.contains(&echoed)));
        assert_eq!(names, ["safe-model"]);
        provider.store(Some("newer-fixture")).unwrap();
        assert!(matches!(client.test(&database), Err(Failure::Cancelled)));
        provider.store(None).unwrap();
        assert!(matches!(client.test(&database), Err(Failure::MissingKey)));
        assert!(matches!(settings.connect(), Err(Failure::MissingKey)));
    }
}

#[cfg(all(feature = "native-smoke", target_os = "macos"))]
#[test]
fn content_requests_require_current_consent_at_dispatch() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    if !in_fixture_process() {
        return;
    }
    Platform::isolate_smoke_preferences();
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("wdrop.sqlite");
    for provider in [Provider::Decisions, Provider::Anthropic] {
        let _cleanup = SavedKey(provider);
        provider
            .store(Some(&uuid::Uuid::new_v4().to_string()))
            .unwrap();
        let settings = Settings {
            provider,
            model: "demo-model".into(),
            url: "https://fixture.invalid".into(),
        };
        let mut client = settings.connect().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        client.agent = ureq::Agent::config_builder().middleware(move |_: Request<SendBody>, _: MiddlewareNext| {
            count.fetch_add(1, Ordering::Relaxed);
            let result = json!({"model":"demo-model", "answers":{"category":{"choice":"other","type":"choice"}}});
            Ok(Response::new(Body::builder().data(result.to_string())))
        }).build().into();
        let send = || {
            if provider.general() {
                client.chat("fixture", None).map(|_| ())
            } else {
                client
                    .decide(
                        &database,
                        &json!({"name":"fixture"}),
                        &Catalog::default().automatic(),
                    )
                    .map(|_| ())
            }
        };
        Platform::set_preference_bool(Pref::CLASSIFICATION_ENABLED, true);
        Platform::set_preference_bool(Pref::CLASSIFICATION_HAS_SHOWN_DISCLOSURE, false);
        Platform::set_preference_double(Pref::CLASSIFICATION_ENABLED_SINCE, 0.);
        assert_eq!(send(), Err(Failure::Cancelled));
        Platform::set_preference_bool(Pref::CLASSIFICATION_HAS_SHOWN_DISCLOSURE, true);
        assert_eq!(send(), Err(Failure::Cancelled));
        Platform::set_preference_double(Pref::CLASSIFICATION_ENABLED_SINCE, 1.);
        send().unwrap();
        Platform::set_preference_bool(Pref::CLASSIFICATION_ENABLED, false);
        assert_eq!(send(), Err(Failure::Cancelled));
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }
    Platform::clear_smoke_preferences();
}
