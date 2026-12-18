use super::*;
use client::Decision;
use std::{
    cell::Cell,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

// Changing the key or catalog also invalidates a response that is already in flight.
static REVISION: AtomicU64 = AtomicU64::new(0);
pub(super) fn invalidate() {
    REVISION.fetch_add(1, Ordering::SeqCst);
}
fn revision() -> u64 {
    REVISION.load(Ordering::SeqCst)
}

struct Status(Rc<Cell<&'static str>>);
impl gpui::Global for Status {}

pub(super) fn status(app: &App) -> &'static str {
    app.try_global::<Status>().map_or("Working", |s| s.0.get())
}

fn menu_status(key: &'static str, chinese: bool) -> Option<&'static str> {
    if !enabled() {
        return None;
    }
    let key = if Platform::preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, false) {
        "API key is invalid"
    } else {
        key
    };
    Some(crate::localized(key, chinese, false))
}

struct Pending {
    scope: db::Scope,
    revision: u64,
    item: db::Item,
    answer: Option<Decision>,
    cutoff: f64,
}

#[derive(Default)]
struct Worker {
    // Keep only the result of an idle configuration check, never the credential.
    configured: Option<(u64, bool)>,
    pending: Option<Pending>,
}

impl Worker {
    fn tick(&mut self, path: &Path) -> Result<bool, Failure> {
        if !enabled() || Platform::preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, false) {
            self.pending = None;
            return Ok(false);
        }
        let version = revision();
        let scope = db::Scope::load();
        let db = db::open(path, true)?;
        if self.pending.is_none() {
            let Some(item) = db::next(&db, &scope)? else {
                // Without work, connect() never runs and the queue would report Working
                // even after the model was cleared. Probe once per settings revision.
                if self
                    .configured
                    .is_none_or(|(checked, _)| checked != version)
                {
                    let provider = Provider::selected(false);
                    let settings = Settings::load(provider);
                    let configured = settings.valid()
                        && !settings.model().is_empty()
                        && provider.key()?.is_some();
                    self.configured = Some((version, configured));
                }
                if self.configured == Some((version, false)) {
                    return Err(Failure::MissingKey);
                }
                return Ok(false);
            };
            let choices = Catalog::load().automatic();
            let cutoff = threshold();
            let answer = if let Some(found) = db::reuse(&db, &item, &choices)? {
                Some(found)
            } else {
                let settings = Settings::load(Provider::selected(false));
                let client = settings.connect()?;
                self.configured = Some((version, true));
                if !scope.current() || revision() != version {
                    return Ok(false);
                }
                // Keychain access can block while the user unlocks it. Read the eligible row again.
                if !db::matches_request(&db, &scope, &item)? {
                    return Ok(false);
                }
                let mut response = client.decide(path, &item.state, &choices);
                if matches!(&response, Err(Failure::Length))
                    && scope.current()
                    && revision() == version
                    && db::matches_request(&db, &scope, &item)?
                    && let Some(text) = item.state["text_excerpt"].as_str()
                {
                    let mut short = item.state.clone();
                    short["text_excerpt"] = text
                        .chars()
                        .take((text.chars().count() / 4).max(200))
                        .collect::<String>()
                        .into();
                    response = client.decide(path, &short, &choices);
                }
                if revision() != version || !scope.current() {
                    return Ok(false);
                }
                match response {
                    Ok(decision) => Some(decision),
                    Err(error) if error.item_error() => None,
                    Err(error) => return Err(error),
                }
            };
            self.pending = Some(Pending {
                scope,
                revision: version,
                item,
                answer,
                cutoff,
            });
        }
        // A busy database retries the write with the existing response, avoiding another paid call.
        if let Some(pending) = &self.pending
            && pending.revision == revision()
            && pending.scope.current()
        {
            db::save(
                &db,
                &pending.scope,
                &pending.item,
                pending.answer.as_ref(),
                pending.cutoff,
            )?;
        }
        self.pending = None;
        Ok(true)
    }
}

pub(super) fn start(path: PathBuf, cx: &mut App) {
    let current = Rc::new(Cell::new("Working"));
    cx.set_global(Status(current.clone()));
    crate::services::with_status(cx, |item, chinese| {
        item.set_classification_handler(move || menu_status(current.get(), chinese));
    });
    cx.spawn(async move |cx| {
        let mut worker = Worker::default();
        let mut backoff = 1;
        loop {
            let version = revision();
            let db_path = path.clone();
            let (returned, result) = cx
                .background_spawn(async move {
                    let result = worker.tick(&db_path);
                    (worker, result)
                })
                .await;
            worker = returned;
            if version != revision() {
                continue;
            }
            let (status_key, delay) = match result {
                Ok(false)
                    if enabled()
                        && Platform::preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, false) =>
                {
                    ("API key is invalid", 3)
                }
                Ok(progress) => {
                    backoff = 1;
                    ("Working", if progress { 0 } else { 3 })
                }
                Err(Failure::InvalidKey) => {
                    Platform::set_preference_bool(Pref::CLASSIFICATION_KEY_VERIFIED, false);
                    Platform::set_preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, true);
                    ("API key is invalid", 3)
                }
                Err(Failure::RateLimit(delay)) => {
                    ("Too many requests, retrying later", delay.clamp(1, 300))
                }
                Err(Failure::MissingKey | Failure::Keychain) => ("Not set up: add an API key", 10),
                Err(error) => {
                    backoff = (backoff * 2).min(300);
                    let message = if error == Failure::Offline {
                        "Network unavailable, will continue when online"
                    } else {
                        "Service unavailable, retrying later"
                    };
                    (message, backoff)
                }
            };
            let saved = matches!(result, Ok(true));
            if cx
                .update(|app| {
                    if status(app) == status_key && !saved {
                        return;
                    }
                    app.global::<Status>().0.set(status_key);
                    for handle in app
                        .windows()
                        .into_iter()
                        .filter_map(|w| w.downcast::<ManagementWindow>())
                    {
                        let _ = handle.update(app, |m, _, cx| {
                            if m.database != path {
                                return;
                            }
                            if saved {
                                m.intelligence.usage = db::usage(&path).ok();
                                m.refresh(cx);
                            }
                            cx.notify();
                        });
                    }
                })
                .is_err()
            {
                break;
            }
            for _ in 0..delay {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if version != revision() || !enabled() {
                    break;
                }
            }
        }
    })
    .detach();
}

#[cfg(all(test, feature = "native-smoke", target_os = "macos"))]
#[gpui::test]
fn status_menu_follows_classification_queue_and_preferences(cx: &mut gpui::TestAppContext) {
    Platform::isolate_smoke_preferences();
    Platform::set_preference_bool(Pref::CLASSIFICATION_ENABLED, true);
    assert_eq!(menu_status("Working", false), None);
    Platform::set_preference_bool(Pref::CLASSIFICATION_HAS_SHOWN_DISCLOSURE, true);
    Platform::set_preference_double(Pref::CLASSIFICATION_ENABLED_SINCE, 1.0);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wdrop.sqlite");
    wdrop_persistence::DatabaseWriter::open(&path).unwrap();
    cx.update(|app| start(path, app));
    cx.run_until_parked();
    cx.update(|app| assert_eq!(status(app), "Not set up: add an API key"));
    assert_eq!(
        menu_status("Too many requests, retrying later", false),
        Some("Too many requests, retrying later")
    );
    Platform::set_preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, true);
    assert_eq!(menu_status("Working", true), Some("API Key 无效"));
    Platform::set_preference_bool(Pref::CLASSIFICATION_ENABLED, false);
    assert_eq!(menu_status("Working", false), None);
    for key in [
        Pref::CLASSIFICATION_ENABLED,
        Pref::CLASSIFICATION_HAS_SHOWN_DISCLOSURE,
        Pref::CLASSIFICATION_ENABLED_SINCE,
        Pref::CLASSIFICATION_KEY_REJECTED,
    ] {
        Platform::remove_preference(key);
    }
}
