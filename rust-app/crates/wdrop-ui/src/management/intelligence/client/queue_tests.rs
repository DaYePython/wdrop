use super::super::{credentials::in_fixture_process, queue};
use super::*;
use gpui::TestAppContext;
use std::{
    io,
    sync::{Arc, Mutex, OnceLock},
};
use ureq::{
    Body, SendBody,
    http::{Request, Response},
    middleware::MiddlewareNext,
};
use wdrop_persistence::{DatabaseReader, DatabaseWriter};

// Each fixture runs in its own process. Intercept serialized HTTP at the last
// boundary so the actual GPUI queue, credentials and response handling run.
pub(super) static TRANSPORT: OnceLock<ureq::Agent> = OnceLock::new();

struct Fixture {
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
    provider: Provider,
    calls: Arc<Mutex<Vec<Value>>>,
}

impl Fixture {
    fn new(
        provider: Provider,
        reply: impl Fn(usize) -> Result<Response<Body>, ureq::Error> + Send + Sync + 'static,
    ) -> Self {
        Platform::isolate_smoke_preferences();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wdrop.sqlite");
        DatabaseWriter::open(&path)
            .unwrap()
            .add_text("Fixture note", None)
            .unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let log = calls.clone();
        let agent = ureq::Agent::config_builder()
            .middleware(move |req: Request<SendBody>, _: MiddlewareNext| {
                assert_eq!(req.uri().host(), Some("provider.invalid"));
                assert_eq!(
                    req.uri().path(),
                    if provider == Provider::Jev {
                        "/v1/systemone"
                    } else {
                        "/decisions"
                    }
                );
                let body: Value = serde_json::from_reader(req.into_body().into_reader()).unwrap();
                let mut requests = log.lock().unwrap();
                requests.push(body);
                reply(requests.len())
            })
            .build()
            .into();
        assert!(TRANSPORT.set(agent).is_ok());
        provider.select();
        Platform::set_preference_fields(
            provider.fields(),
            "test-model",
            "https://provider.invalid",
        );
        Self {
            _dir: dir,
            path,
            provider,
            calls,
        }
    }

    fn enable(&self) {
        self.provider.store(Some("fixture-key")).unwrap();
        Platform::set_preference_bool(Pref::CLASSIFICATION_HAS_SHOWN_DISCLOSURE, true);
        Platform::set_preference_double(Pref::CLASSIFICATION_ENABLED_SINCE, 1.);
        Platform::set_preference_bool(Pref::CLASSIFICATION_ENABLED, true);
    }

    fn start(&self, cx: &mut TestAppContext) {
        cx.update(|app| queue::start(self.path.clone(), app));
        cx.run_until_parked();
    }

    fn category(&self) -> Option<String> {
        DatabaseReader::open(&self.path)
            .unwrap()
            .recent_items("library", 1)
            .unwrap()
            .remove(0)
            .category
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.provider.store(None);
        Platform::clear_smoke_preferences();
    }
}

fn advance(cx: &mut TestAppContext, seconds: usize) {
    for _ in 0..seconds {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
    }
}

fn success(provider: Provider) -> Response<Body> {
    let choice = json!({"type":"choice","choice":"other","confidence":0.95,"name":"category"});
    let answer = if provider == Provider::Jev {
        json!({"answers":{"category":choice}})
    } else {
        json!({"answers":[choice]})
    };
    Response::new(Body::builder().data(answer.to_string()))
}

#[gpui::test]
fn offline_queue_resumes_and_saves_once(cx: &mut TestAppContext) {
    if !in_fixture_process() {
        return;
    }
    struct InterruptedBody;
    impl io::Read for InterruptedBody {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::NetworkDown.into())
        }
    }
    let fixture = Fixture::new(Provider::Jev, |call| match call {
        1 => Err(ureq::Error::Io(io::ErrorKind::NetworkUnreachable.into())),
        2 => Ok(Response::new(Body::builder().reader(InterruptedBody))),
        3 => Ok(success(Provider::Jev)),
        _ => panic!("duplicate request"),
    });
    fixture.enable();
    fixture.start(cx);
    cx.update(|app| {
        assert_eq!(
            queue::status(app),
            "Network unavailable, will continue when online"
        )
    });
    assert_eq!(fixture.category(), None);
    advance(cx, 2);
    cx.update(|app| {
        assert_eq!(
            queue::status(app),
            "Network unavailable, will continue when online"
        )
    });
    assert_eq!(fixture.category(), None);
    advance(cx, 4);
    assert_eq!(fixture.category().as_deref(), Some("other"));
    cx.update(|app| assert_eq!(queue::status(app), "Working"));
    advance(cx, 3);
    assert_eq!(fixture.calls.lock().unwrap().len(), 3);
}

#[gpui::test]
fn rejected_key_pauses_queue_until_replaced(cx: &mut TestAppContext) {
    if !in_fixture_process() {
        return;
    }
    let fixture = Fixture::new(Provider::Decisions, |call| match call {
        1 => Response::builder()
            .status(401)
            .body(Body::builder().data("invalid key"))
            .map_err(Into::into),
        2 => Ok(success(Provider::Decisions)),
        _ => panic!("duplicate request"),
    });
    fixture.enable();
    Platform::set_preference_bool(Pref::CLASSIFICATION_KEY_VERIFIED, true);
    fixture.start(cx);
    assert!(Platform::preference_bool(
        Pref::CLASSIFICATION_KEY_REJECTED,
        false
    ));
    assert!(!Platform::preference_bool(
        Pref::CLASSIFICATION_KEY_VERIFIED,
        true
    ));
    advance(cx, 9);
    cx.update(|app| assert_eq!(queue::status(app), "API key is invalid"));
    assert_eq!(fixture.calls.lock().unwrap().len(), 1);
    assert_eq!(fixture.category(), None);
    fixture.provider.store(Some("replacement-fixture")).unwrap();
    Platform::set_preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, false);
    queue::invalidate();
    advance(cx, 1);
    assert_eq!(fixture.category().as_deref(), Some("other"));
    assert_eq!(fixture.calls.lock().unwrap().len(), 2);
}

#[gpui::test]
fn only_approved_fields_leave_after_opt_in_and_retries_respect_limits(cx: &mut TestAppContext) {
    if !in_fixture_process() {
        return;
    }
    let fixture = Fixture::new(Provider::Decisions, |call| match call {
        1 => Ok(Response::builder()
            .status(429)
            .header("retry-after", "4")
            .body(Body::builder().data(""))
            .unwrap()),
        2 => Ok(Response::builder()
            .status(413)
            .body(Body::builder().data(""))
            .unwrap()),
        3 => Ok(success(Provider::Decisions)),
        _ => panic!("unexpected request"),
    });
    let conn = db::open(&fixture.path, true).unwrap();
    conn.execute(
        "UPDATE item SET storage='reference', kind='pdf', title='report.pdf',
        byteSize=4200, searchText=?1, extractedAt=createdAt, recognizedText='private OCR',
        sourceApp='private.bundle', sourceAppName='Preview'",
        [format!(
            "/private/dir/report.pdf\n{}private tail",
            "文".repeat(800)
        )],
    )
    .unwrap();
    Platform::set_preference_integer(Pref::CLASSIFICATION_EXCERPT_LENGTH, 800);
    fixture.provider.store(Some("fixture-key")).unwrap();
    fixture.start(cx);
    Platform::set_preference_bool(Pref::CLASSIFICATION_ENABLED, true);
    advance(cx, 3);
    Platform::set_preference_bool(Pref::CLASSIFICATION_HAS_SHOWN_DISCLOSURE, true);
    advance(cx, 3);
    fixture.provider.store(None).unwrap();
    Platform::set_preference_double(Pref::CLASSIFICATION_ENABLED_SINCE, 1.);
    advance(cx, 3);
    assert!(fixture.calls.lock().unwrap().is_empty());
    cx.update(|app| assert_eq!(queue::status(app), "Not set up: add an API key"));
    fixture.provider.store(Some("fixture-key")).unwrap();
    queue::invalidate();
    advance(cx, 1);
    cx.update(|app| assert_eq!(queue::status(app), "Too many requests, retrying later"));
    advance(cx, 3);
    assert_eq!(fixture.calls.lock().unwrap().len(), 1);
    advance(cx, 1);
    let requests = fixture.calls.lock().unwrap();
    assert_eq!(requests.len(), 3);
    for (body, size) in requests.iter().zip([800, 800, 200]) {
        assert_eq!(body["model"], "test-model");
        let input: Value = serde_json::from_str(body["input"].as_str().unwrap()).unwrap();
        assert_eq!(
            input,
            json!({"name":"report.pdf","kind":"pdf","size_bytes":4200,
            "source_app":"Preview", "text_excerpt":"文".repeat(size)})
        );
        assert!(!body.to_string().contains("private"));
    }
    assert_eq!(fixture.category().as_deref(), Some("other"));
}

#[gpui::test]
fn withdrawing_consent_in_flight_discards_answer_and_stops_queue(cx: &mut TestAppContext) {
    if !in_fixture_process() {
        return;
    }
    let fixture = Fixture::new(Provider::Jev, |call| {
        assert_eq!(call, 1);
        Platform::set_preference_bool(Pref::CLASSIFICATION_ENABLED, false);
        queue::invalidate();
        Ok(success(Provider::Jev))
    });
    let conn = db::open(&fixture.path, true).unwrap();
    conn.execute(
        "UPDATE item SET kind='link', title=?1, searchText=?1, recognizedText='local OCR'",
        ["https://example.invalid/guide?private=1#anchor"],
    )
    .unwrap();
    fixture.enable();
    Platform::set_preference_bool(Pref::CLASSIFICATION_LIBRARY, false);
    fixture.start(cx);
    advance(cx, 3);
    assert!(fixture.calls.lock().unwrap().is_empty());
    Platform::set_preference_bool(Pref::CLASSIFICATION_LIBRARY, true);
    queue::invalidate();
    advance(cx, 1);
    advance(cx, 10);
    assert_eq!(fixture.category(), None);
    let requests = fixture.calls.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0]["state"],
        json!({"name":"https://example.invalid/guide", "kind":"link", "text_excerpt":"https://example.invalid/guide"})
    );
    assert!(!requests[0].to_string().contains("private"));
}
