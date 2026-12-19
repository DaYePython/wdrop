use crate::{Catalog, Client, Failure, Settings};
use std::path::Path;
use unicode_segmentation::UnicodeSegmentation;
use wdrop_domain::{ClassificationDecision, ClassificationScope};
use wdrop_persistence::{ClassificationCandidate, ClassificationStore};

pub const QUEUE_CONCURRENCY: usize = 4;
const MAX_RETRIES: u8 = 5;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueStatus {
    Working,
    ApiKeyInvalid,
    MissingKey,
    Offline,
    RateLimited,
    ServiceUnavailable,
}

impl QueueStatus {
    pub const fn localization_key(self) -> &'static str {
        match self {
            Self::Working => "Working",
            Self::ApiKeyInvalid => "API key is invalid",
            Self::MissingKey => "Not set up: add an API key",
            Self::Offline => "Network unavailable, will continue when online",
            Self::RateLimited => "Too many requests, retrying later",
            Self::ServiceUnavailable => "Service unavailable, retrying later",
        }
    }
}

pub trait QueueHost {
    fn enabled(&self) -> bool;
    fn key_rejected(&self) -> bool;
    fn scope(&self) -> ClassificationScope;
    fn scope_current(&self, scope: &ClassificationScope) -> bool;
    fn revision(&self) -> u64;
    fn settings(&self) -> Settings;
    fn key(&self) -> Result<Option<String>, Failure>;
    fn catalog(&self) -> Catalog;
    fn threshold(&self) -> f64;

    fn connect_client(&self, settings: &Settings, key: &str) -> Result<Client, Failure> {
        settings.connect(key)
    }

    fn note_key_verified(&self) {}

    fn concurrency(&self) -> usize {
        QUEUE_CONCURRENCY
    }

    fn wait_one_second(&self) {
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

struct Batch<'host, Host> {
    host: &'host Host,
    database: &'host Path,
    scope: ClassificationScope,
    revision: u64,
    cutoff: f64,
    choices: Vec<(String, String)>,
}

impl<Host: QueueHost> Batch<'_, Host> {
    fn current(&self) -> bool {
        self.host.revision() == self.revision
            && self.host.enabled()
            && !self.host.key_rejected()
            && self.host.scope_current(&self.scope)
    }

    fn evaluate(
        &self,
        client: &Client,
        item: &ClassificationCandidate,
    ) -> Result<ClassificationDecision, Failure> {
        let store = ClassificationStore::open_read_only(self.database)?;
        let mut shortened = None;
        let mut attempt = 0;
        loop {
            if !store.matches_request(&self.scope, item)? || !self.current() {
                return Err(Failure::Cancelled);
            }
            let state = shortened.as_ref().unwrap_or(&item.state);
            let result = client.decide_domain(self.database, state, &self.choices);
            let delay = match result {
                Err(Failure::Length) if shortened.is_none() => {
                    let mut short = item.state.clone();
                    if let Some(text) = item.state["text_excerpt"].as_str() {
                        short["text_excerpt"] = text
                            .graphemes(true)
                            .take((text.graphemes(true).count() / 4).max(200))
                            .collect::<String>()
                            .into();
                    }
                    shortened = Some(short);
                    continue;
                }
                Err(Failure::RateLimit(seconds)) if attempt < MAX_RETRIES => seconds.clamp(1, 300),
                Err(
                    Failure::RateLimitedWithoutDelay | Failure::Server(_) | Failure::Connection,
                ) if attempt < MAX_RETRIES => 1 << attempt,
                _ => return result,
            };
            if !self.current() || !store.matches_request(&self.scope, item)? {
                return Err(Failure::Cancelled);
            }
            attempt += 1;
            for _ in 0..delay {
                if !self.current() {
                    return Err(Failure::Cancelled);
                }
                self.host.wait_one_second();
            }
        }
    }
}

type PendingSave = (ClassificationCandidate, Option<ClassificationDecision>);

#[derive(Default)]
pub struct Worker {
    configured: Option<bool>,
    generation: Option<(u64, ClassificationScope)>,
    pending: Vec<PendingSave>,
    saved: bool,
    offline_attempts: u8,
}

impl Worker {
    pub fn saved(&self) -> bool {
        self.saved
    }

    pub fn pause_seconds(&mut self, failure: Failure) -> u64 {
        if failure == Failure::Offline && self.offline_attempts < MAX_RETRIES {
            let seconds = 1 << self.offline_attempts;
            self.offline_attempts += 1;
            return seconds;
        }
        self.offline_attempts = 0;
        300
    }

    pub fn tick(
        &mut self,
        host: &(impl QueueHost + Sync),
        database: &Path,
    ) -> Result<bool, Failure> {
        self.saved = false;
        if !host.enabled() || host.key_rejected() {
            *self = Self::default();
            return Ok(false);
        }
        let revision = host.revision();
        let scope = host.scope();
        if self
            .generation
            .as_ref()
            .is_none_or(|(version, previous)| *version != revision || *previous != scope)
        {
            *self = Self::default();
            self.generation = Some((revision, scope.clone()));
        }
        let store = ClassificationStore::open(database)?;
        let batch = Batch {
            host,
            database,
            scope,
            revision,
            cutoff: host.threshold(),
            choices: host.catalog().automatic(),
        };
        let result = self.process(&batch, &store);
        if !batch.current() {
            *self = Self::default();
            return Ok(false);
        }
        if result != Err(Failure::Offline) {
            self.offline_attempts = 0;
        }
        result
    }

    fn persist(
        &mut self,
        batch: &Batch<impl QueueHost>,
        store: &ClassificationStore,
    ) -> Result<(), Failure> {
        self.pending.retain(|(item, answer)| {
            match store.save_if_current(&batch.scope, item, answer.as_ref(), batch.cutoff, || {
                batch.current()
            }) {
                Ok(saved) => {
                    self.saved |= saved;
                    false
                }
                Err(_) => true,
            }
        });
        if !self.pending.is_empty() {
            return Err(Failure::Storage);
        }
        Ok(())
    }

    fn process(
        &mut self,
        batch: &Batch<impl QueueHost + Sync>,
        store: &ClassificationStore,
    ) -> Result<bool, Failure> {
        self.persist(batch, store)?;
        let host = batch.host;
        let limit = host.concurrency().clamp(1, QUEUE_CONCURRENCY);
        let mut candidates = store.next_batch(&batch.scope, limit)?;
        if candidates.is_empty() {
            if self.configured.is_none() {
                let settings = host.settings();
                let valid =
                    settings.valid() && !settings.model().is_empty() && host.key()?.is_some();
                self.configured = Some(valid);
            }
            if self.configured == Some(false) {
                return Err(Failure::MissingKey);
            }
            return Ok(self.saved);
        }
        let mut client = None;
        let mut answered = false;
        let mut ambiguous = Vec::new();
        let mut halt = None;
        let mut active = Vec::new();
        std::thread::scope(|threads| {
            let (sender, receiver) = std::sync::mpsc::channel();
            loop {
                for item in candidates.drain(..) {
                    if !batch.current() || halt.is_some() || active.len() >= limit {
                        break;
                    }
                    if active.contains(&item.id) {
                        continue;
                    }
                    match store.reuse_if_current(&batch.scope, &item, || batch.current()) {
                        Ok(true) => {
                            self.saved = true;
                            continue;
                        }
                        Err(_) => {
                            halt = Some(Failure::Storage);
                            break;
                        }
                        Ok(false) => {}
                    }
                    let connection = client.get_or_insert_with(|| {
                        let settings = host.settings();
                        let key = host.key()?.ok_or(Failure::MissingKey)?;
                        host.connect_client(&settings, &key)
                    });
                    let connection = match connection {
                        Ok(connection) => connection.clone(),
                        Err(error) => {
                            halt = Some(*error);
                            break;
                        }
                    };
                    self.configured = Some(true);
                    active.push(item.id.clone());
                    let sender = sender.clone();
                    threads.spawn(move || {
                        let outcome =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                batch.evaluate(&connection, &item)
                            }))
                            .unwrap_or(Err(Failure::Connection));
                        let _ = sender.send((item, outcome));
                    });
                }
                if active.is_empty() {
                    break;
                }
                let (item, result) = receiver.recv().expect("分类线程返回结果");
                active.retain(|id| id != &item.id);
                if !batch.current() {
                    break;
                }
                match result {
                    Ok(answer) => {
                        answered = true;
                        self.pending.push((item, Some(answer)));
                    }
                    Err(Failure::Cancelled) => {}
                    Err(error) if error.item_error() => self.pending.push((item, None)),
                    Err(Failure::Server(_) | Failure::Configuration(_)) => ambiguous.push(item),
                    Err(error) => {
                        if halt.is_none()
                            || error == Failure::InvalidKey
                            || (error == Failure::Offline && halt != Some(Failure::InvalidKey))
                        {
                            halt = Some(error);
                        }
                    }
                }
                if !active.is_empty() && halt.is_none() && ambiguous.is_empty() {
                    let refill = self
                        .persist(batch, store)
                        .and_then(|()| Ok(store.next_batch(&batch.scope, limit)?));
                    match refill {
                        Ok(items) => candidates = items,
                        Err(error) => halt = Some(error),
                    }
                }
            }
        });
        if !batch.current() {
            return Ok(false);
        }
        if answered && halt != Some(Failure::InvalidKey) {
            host.note_key_verified();
        }
        let saved = self.persist(batch, store);
        if let Some(error) = halt {
            return Err(error);
        }
        saved?;
        if !ambiguous.is_empty() {
            for item in ambiguous {
                if !store.matches_request(&batch.scope, &item)? || !batch.current() {
                    continue;
                }
                if !answered {
                    let connection = client
                        .as_ref()
                        .and_then(|result| result.as_ref().ok())
                        .ok_or(Failure::Connection)?;
                    connection
                        .test_connection_with_catalog(batch.database, &batch.host.catalog())?;
                    if !batch.current() {
                        return Ok(false);
                    }
                    host.note_key_verified();
                    answered = true;
                }
                self.pending.push((item, None));
            }
            self.persist(batch, store)?;
        }
        Ok(true)
    }
}

impl From<wdrop_persistence::PersistenceError> for Failure {
    fn from(_: wdrop_persistence::PersistenceError) -> Self {
        Self::Storage
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    use ureq::{
        Body, SendBody,
        http::{Request, Response, StatusCode},
        middleware::MiddlewareNext,
    };
    use wdrop_persistence::DatabaseWriter;

    struct FakeHost {
        scope: ClassificationScope,
        catalog: Catalog,
        agent: ureq::Agent,
        verified: AtomicBool,
        seconds: Arc<AtomicUsize>,
    }

    impl QueueHost for FakeHost {
        fn enabled(&self) -> bool {
            true
        }
        fn key_rejected(&self) -> bool {
            false
        }
        fn scope(&self) -> ClassificationScope {
            self.scope.clone()
        }
        fn scope_current(&self, scope: &ClassificationScope) -> bool {
            *scope == self.scope
        }
        fn revision(&self) -> u64 {
            1
        }
        fn settings(&self) -> Settings {
            Settings::load(
                crate::Provider::Jev,
                "jev-test".into(),
                "https://provider.invalid".into(),
            )
        }
        fn key(&self) -> Result<Option<String>, Failure> {
            Ok(Some("test-key".into()))
        }
        fn catalog(&self) -> Catalog {
            self.catalog.clone()
        }
        fn threshold(&self) -> f64 {
            0.6
        }
        fn connect_client(&self, settings: &Settings, key: &str) -> Result<Client, Failure> {
            settings.connect_with_agent(key, Some(self.agent.clone()))
        }
        fn wait_one_second(&self) {
            self.seconds.fetch_add(1, Ordering::SeqCst);
        }
        fn note_key_verified(&self) {
            self.verified.store(true, Ordering::SeqCst);
        }
    }

    fn fake_host(reply: impl Fn(String) -> Response<Body> + Send + Sync + 'static) -> FakeHost {
        let agent = ureq::Agent::config_builder()
            .middleware(move |request: Request<SendBody>, _: MiddlewareNext| {
                let body: Value =
                    serde_json::from_reader(request.into_body().into_reader()).unwrap();
                Ok(reply(body.to_string()))
            })
            .build()
            .into();
        FakeHost {
            catalog: Catalog::default(),
            scope: ClassificationScope {
                since: [None, Some(0.1), Some(0.1)],
                ignored_apps: Vec::new(),
                excerpt_length: 4000,
                epoch: 0,
            },
            agent,
            verified: AtomicBool::new(false),
            seconds: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn answer() -> Response<Body> {
        let reply = json!({
            "model": "jev-test",
            "answers": {"category": {
                "type": "choice", "choice": "invoice_receipt", "confidence": 0.92
            }},
            "usage": {"input_tokens": 25}
        });
        Response::new(Body::builder().data(reply.to_string()))
    }

    fn failure(status: StatusCode) -> Response<Body> {
        Response::builder()
            .status(status)
            .header("retry-after", "3")
            .body(Body::builder().data("error"))
            .unwrap()
    }

    #[test]
    fn existing_result_keeps_original_confidence_until_explicit_reclassification() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("test.sqlite");
        let writer = DatabaseWriter::open(&path).unwrap();
        writer.add_text("original receipt", None).unwrap();
        let store = ClassificationStore::open(&path).unwrap();
        store.execute_batch("UPDATE item SET category='invoice_receipt', categorySource='jev',
            categoryConfidence=0.53, categoryModel='previous', classifiedAt=createdAt, contentHash='same'").unwrap();
        writer.add_text("copied receipt", None).unwrap();
        store
            .execute_batch("UPDATE item SET contentHash='same' WHERE classifiedAt IS NULL")
            .unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = calls.clone();
        let host = fake_host(move |_| {
            observed.fetch_add(1, Ordering::SeqCst);
            answer()
        });
        let mut worker = Worker::default();
        assert_eq!(worker.tick(&host, &path), Ok(true));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(store.query_row("SELECT COUNT(*) FROM item WHERE categoryConfidence=0.53 AND categoryModel='previous' AND category='invoice_receipt'", [], |row| row.get::<_, i64>(0)).unwrap(), 2);
        store.execute_batch("UPDATE item SET classificationRequest='redo', classificationForcesRequest=1 WHERE rowID=(SELECT MAX(rowID) FROM item)").unwrap();
        assert_eq!(worker.tick(&host, &path), Ok(true));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn refills_slots_before_slow_request_finishes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.sqlite");
        let writer = DatabaseWriter::open(&path).unwrap();
        for index in 0..5 {
            writer
                .add_text(&format!("receipt number {index}"), None)
                .unwrap();
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let receiver = std::sync::Mutex::new(receiver);
        let refilled = Arc::new(AtomicBool::new(false));
        let observed = refilled.clone();
        let host = fake_host(move |body| {
            if body.contains("receipt number 4") {
                let received = receiver
                    .lock()
                    .unwrap()
                    .recv_timeout(std::time::Duration::from_secs(3));
                observed.store(received.is_ok(), Ordering::SeqCst);
            } else if body.contains("receipt number 0") {
                let _ = sender.send(());
            }
            answer()
        });
        let mut worker = Worker::default();
        assert_eq!(worker.tick(&host, &path), Ok(true));
        assert!(refilled.load(Ordering::SeqCst));
        let store = ClassificationStore::open(&path).unwrap();
        assert_eq!(store.count(Some("invoice_receipt")).unwrap(), 5);
    }

    #[test]
    fn failed_probe_keeps_item_queued_until_service_recovers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.sqlite");
        DatabaseWriter::open(&path)
            .unwrap()
            .add_text("PRIVATE_PAYLOAD", None)
            .unwrap();
        let probes = Arc::new(AtomicUsize::new(0));
        let requests = probes.clone();
        let mut host = fake_host(move |body| {
            assert!(body.contains("custom_recipes"));
            if !body.contains("PRIVATE_PAYLOAD") && requests.fetch_add(1, Ordering::SeqCst) > 0 {
                return answer();
            }
            failure(StatusCode::INTERNAL_SERVER_ERROR)
        });
        host.catalog
            .add("食谱", "Cooking recipes", "Recipes")
            .unwrap();
        let mut worker = Worker::default();
        assert_eq!(worker.tick(&host, &path), Err(Failure::Server(500)));
        let store = ClassificationStore::open(&path).unwrap();
        assert!(store.next(&host.scope).unwrap().is_some());
        assert_eq!(worker.tick(&host, &path), Ok(true));
        assert_eq!(probes.load(Ordering::SeqCst), 2);
        assert!(store.next(&host.scope).unwrap().is_none());
    }

    #[test]
    fn offline_backoff_resets_after_queue_pause() {
        let mut worker = Worker::default();
        for delay in [1, 2, 4, 8, 16, 300, 1] {
            assert_eq!(worker.pause_seconds(Failure::Offline), delay);
        }
    }

    #[test]
    fn rate_limit_without_retry_after_backs_off_and_keeps_item_queued() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.sqlite");
        DatabaseWriter::open(&path)
            .unwrap()
            .add_text("limited receipt", None)
            .unwrap();
        let seconds = Arc::new(AtomicUsize::new(0));
        let clock = seconds.clone();
        let (sender, requests) = std::sync::mpsc::channel();
        let mut host = fake_host(move |_| {
            sender.send(clock.load(Ordering::SeqCst)).unwrap();
            Response::builder()
                .status(StatusCode::TOO_MANY_REQUESTS)
                .body(Body::builder().data("error"))
                .unwrap()
        });
        host.seconds = seconds;
        let mut worker = Worker::default();
        let error = worker.tick(&host, &path).unwrap_err();
        assert_eq!(error, Failure::RateLimitedWithoutDelay);
        assert_eq!(
            requests.try_iter().collect::<Vec<_>>(),
            [0, 1, 3, 7, 15, 31]
        );
        assert_eq!(worker.pause_seconds(error), 300);
        assert!(!worker.saved());
        let store = ClassificationStore::open(&path).unwrap();
        assert!(store.next(&host.scope).unwrap().is_some());
        assert_eq!(store.usage().unwrap().requests, 0);
    }

    #[test]
    fn rate_limit_preserves_successful_sibling_and_respects_retry_after() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.sqlite");
        let writer = DatabaseWriter::open(&path).unwrap();
        writer.add_text("healthy receipt", None).unwrap();
        writer.add_text("LIMITED receipt", None).unwrap();
        let host = fake_host(|body| {
            if body.contains("LIMITED") {
                failure(StatusCode::TOO_MANY_REQUESTS)
            } else {
                answer()
            }
        });
        let mut worker = Worker::default();
        assert_eq!(worker.tick(&host, &path), Err(Failure::RateLimit(3)));
        assert_eq!(host.seconds.load(Ordering::SeqCst), 15);
        assert!(worker.saved());
        let store = ClassificationStore::open(&path).unwrap();
        assert_eq!(store.count(Some("invoice_receipt")).unwrap(), 1);
        assert_eq!(store.next_batch(&host.scope, 4).unwrap().len(), 1);
    }

    #[test]
    fn withdrawn_request_skips_rate_limit_delay() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.sqlite");
        DatabaseWriter::open(&path)
            .unwrap()
            .add_text("limited receipt", None)
            .unwrap();
        let database = path.clone();
        let host = fake_host(move |_| {
            ClassificationStore::open(&database)
                .unwrap()
                .execute_batch("UPDATE item SET zone='clipboard'")
                .unwrap();
            failure(StatusCode::TOO_MANY_REQUESTS)
        });
        let mut worker = Worker::default();
        worker.tick(&host, &path).unwrap();
        assert_eq!(host.seconds.load(Ordering::SeqCst), 0);
        assert!(!worker.saved());
    }

    #[test]
    fn late_answer_counts_usage_and_preserves_manual_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.sqlite");
        DatabaseWriter::open(&path)
            .unwrap()
            .add_text("pending receipt", None)
            .unwrap();
        let database = path.clone();
        let host = fake_host(move |_| {
            ClassificationStore::open(&database)
                .unwrap()
                .execute_batch(
                    "UPDATE item SET categorySource='manual', category='report_doc',
                     classificationRequest=NULL, classificationForcesRequest=0",
                )
                .unwrap();
            answer()
        });
        let mut worker = Worker::default();
        worker.tick(&host, &path).unwrap();
        assert!(!worker.saved());
        let store = ClassificationStore::open(&path).unwrap();
        assert_eq!(store.count(Some("report_doc")).unwrap(), 1);
        let usage = store.usage().unwrap();
        assert_eq!(usage.requests, 1);
        assert_eq!(usage.input_tokens, 25);
    }

    #[test]
    fn withdrawn_request_cancels_shortened_retry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.sqlite");
        let writer = DatabaseWriter::open(&path).unwrap();
        writer.add_text("sensitive receipt", None).unwrap();
        let database = path.clone();
        let calls = Arc::new(AtomicUsize::new(0));
        let requests = calls.clone();
        let host = fake_host(move |_| {
            requests.fetch_add(1, Ordering::SeqCst);
            ClassificationStore::open(&database)
                .unwrap()
                .execute_batch("UPDATE item SET isSensitive=1")
                .unwrap();
            failure(StatusCode::PAYLOAD_TOO_LARGE)
        });
        let mut worker = Worker::default();
        worker.tick(&host, &path).unwrap();
        assert!(!worker.saved());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn storage_retry_reuses_answer_and_discards_revoked_item() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.sqlite");
        let writer = DatabaseWriter::open(&path).unwrap();
        writer.add_text("first receipt", None).unwrap();
        writer.add_text("second receipt", None).unwrap();
        let store = ClassificationStore::open(&path).unwrap();
        store
            .execute_batch(
                "CREATE TRIGGER fail BEFORE UPDATE OF classifiedAt ON item
            BEGIN SELECT RAISE(ABORT,'busy'); END;",
            )
            .unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let requests = calls.clone();
        let host = fake_host(move |_| {
            requests.fetch_add(1, Ordering::SeqCst);
            answer()
        });
        let mut worker = Worker::default();
        assert_eq!(worker.tick(&host, &path), Err(Failure::Storage));
        assert_eq!(worker.pending.len(), 2);
        store
            .execute_batch(
                "DROP TRIGGER fail;
            UPDATE item SET isSensitive=1 WHERE rowid=(SELECT MIN(rowid) FROM item)",
            )
            .unwrap();
        assert_eq!(worker.tick(&host, &path), Ok(true));
        assert!(worker.pending.is_empty());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(store.count(Some("invoice_receipt")).unwrap(), 1);
    }

    #[test]
    fn successful_sibling_resolves_server_failure_without_probe() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("wdrop.sqlite");
        let writer = DatabaseWriter::open(&db_path).unwrap();
        writer
            .add_text("Older healthy note about invoice", None)
            .unwrap();
        writer
            .add_text("POISON_PAYLOAD causing HTTP 500", None)
            .unwrap();

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = calls.clone();
        let host = fake_host(move |body| {
            calls_ref.fetch_add(1, Ordering::SeqCst);
            if body.contains("POISON_PAYLOAD") {
                failure(StatusCode::INTERNAL_SERVER_ERROR)
            } else {
                answer()
            }
        });

        let mut worker = Worker::default();
        assert_eq!(worker.tick(&host, &db_path), Ok(true));
        assert_eq!(calls.load(Ordering::SeqCst), 7);
        assert_eq!(host.seconds.load(Ordering::SeqCst), 31);
        assert_eq!(worker.tick(&host, &db_path), Ok(false));
        assert!(host.verified.load(Ordering::SeqCst));
        let store = ClassificationStore::open_read_only(&db_path).unwrap();
        assert_eq!(store.count(Some("invoice_receipt")).unwrap(), 1);
    }
}
