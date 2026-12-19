use super::*;
use std::{
    cell::Cell,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use wdrop_intelligence::{
    LinkBatchOutcome, QueueHost, QueueStatus, Worker as CoreWorker, process_link_metadata_batch,
};
use wdrop_persistence::{DEFAULT_EXCERPT_LIMIT, DatabaseWriter};

// Changing the key or catalog also invalidates a response that is already in flight.
static REVISION: AtomicU64 = AtomicU64::new(0);
static WAKE: AtomicU64 = AtomicU64::new(0);

pub(super) fn wake() {
    WAKE.fetch_add(1, Ordering::SeqCst);
}
pub(crate) fn invalidate() {
    REVISION.fetch_add(1, Ordering::SeqCst);
}
pub(super) fn revision() -> u64 {
    REVISION.load(Ordering::SeqCst)
}

struct Status(Rc<Cell<&'static str>>);
impl gpui::Global for Status {}

pub(super) fn status(app: &App) -> &'static str {
    app.try_global::<Status>()
        .map_or(QueueStatus::Working.localization_key(), |s| s.0.get())
}

fn menu_status(key: &'static str, chinese: bool) -> Option<&'static str> {
    if !enabled() {
        return None;
    }
    let key = if Platform::preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, false) {
        QueueStatus::ApiKeyInvalid.localization_key()
    } else {
        key
    };
    Some(crate::localized(key, chinese, false))
}

struct PlatformQueueHost;

impl QueueHost for PlatformQueueHost {
    fn enabled(&self) -> bool {
        enabled()
    }

    fn key_rejected(&self) -> bool {
        Platform::preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, false)
    }

    fn scope(&self) -> wdrop_domain::ClassificationScope {
        db::Scope::load().0
    }

    fn scope_current(&self, scope: &wdrop_domain::ClassificationScope) -> bool {
        enabled() && *scope == db::Scope::load().0
    }

    fn revision(&self) -> u64 {
        revision()
    }

    fn settings(&self) -> wdrop_intelligence::Settings {
        Settings::load(client::selected_provider(false)).inner
    }

    fn key(&self) -> Result<Option<String>, Failure> {
        client::read_key(client::selected_provider(false))
    }

    fn catalog(&self) -> Catalog {
        Catalog::load()
    }

    fn threshold(&self) -> f64 {
        threshold()
    }

    fn note_key_verified(&self) {
        Platform::set_preference_bool(Pref::CLASSIFICATION_KEY_VERIFIED, true);
        Platform::set_preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, false);
    }
}

pub(super) fn start(path: PathBuf, cx: &mut App) {
    let current = Rc::new(Cell::new(QueueStatus::Working.localization_key()));
    cx.set_global(Status(current.clone()));
    crate::services::with_status(cx, |item, chinese| {
        item.set_classification_handler(move || menu_status(current.get(), chinese));
    });

    let extraction_path = path.clone();
    cx.spawn(async move |cx| {
        loop {
            let database = extraction_path.clone();
            let processed = cx
                .background_spawn(async move {
                    DatabaseWriter::open(&database).and_then(|writer| {
                        writer.process_extraction_batch(20, DEFAULT_EXCERPT_LIMIT)
                    })
                })
                .await;
            let delay = match processed {
                Ok(0) => 4,
                Ok(_) => {
                    let _ = cx.update(App::refresh_windows);
                    1
                }
                Err(_) => 30,
            };
            cx.background_executor()
                .timer(Duration::from_secs(delay))
                .await;
        }
    })
    .detach();

    let link_path = path.clone();
    cx.spawn(async move |cx| {
        let mut backoff = 0;
        loop {
            let database = link_path.clone();
            let outcome = cx
                .background_spawn(async move {
                    let since = Platform::preference_double(Pref::FETCHES_LINK_TITLES_SINCE, 0.);
                    if !Platform::preference_bool(Pref::FETCHES_LINK_TITLES, false) || since <= 0. {
                        return Ok(LinkBatchOutcome::Idle);
                    }
                    let ignored = Platform::clipboard_preferences().clipboard_ignored_apps;
                    process_link_metadata_batch(&database, since, &ignored, 10, None, || {
                        Platform::preference_bool(Pref::FETCHES_LINK_TITLES, false)
                            && Platform::preference_double(Pref::FETCHES_LINK_TITLES_SINCE, 0.)
                                == since
                            && Platform::clipboard_preferences().clipboard_ignored_apps == ignored
                    })
                })
                .await;
            let delay = match outcome {
                Ok(LinkBatchOutcome::Progressed(_)) => {
                    let _ = cx.update(App::refresh_windows);
                    backoff = 0;
                    1
                }
                Ok(LinkBatchOutcome::Idle) => {
                    backoff = 0;
                    4
                }
                Ok(LinkBatchOutcome::Offline) | Err(_) => {
                    backoff = (backoff + 30).min(300);
                    backoff
                }
            };
            cx.background_executor()
                .timer(Duration::from_secs(delay))
                .await;
        }
    })
    .detach();

    // Background Smart Categories classification worker delegating to `wdrop_intelligence::Worker`.
    cx.spawn(async move |cx| {
        let mut worker = CoreWorker::default();
        loop {
            let version = revision();
            let wake = WAKE.load(Ordering::SeqCst);
            let db_path = path.clone();
            let (returned, result, usage) = cx
                .background_spawn(async move {
                    let result = worker.tick(&PlatformQueueHost, &db_path);
                    let usage = if !matches!(result, Ok(false)) || version != revision() {
                        db::usage(&db_path).ok()
                    } else {
                        None
                    };
                    (worker, result, usage)
                })
                .await;
            worker = returned;
            let stale = version != revision();
            let (status_key, delay) = match result {
                _ if stale => (QueueStatus::Working.localization_key(), 0),
                Ok(false)
                    if enabled()
                        && Platform::preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, false) =>
                {
                    (QueueStatus::ApiKeyInvalid.localization_key(), 3)
                }
                Ok(false) if !enabled() => (QueueStatus::Working.localization_key(), 6),
                Ok(progress) => (
                    QueueStatus::Working.localization_key(),
                    if progress { 0 } else { 3 },
                ),
                Err(Failure::InvalidKey) => {
                    Platform::set_preference_bool(Pref::CLASSIFICATION_KEY_VERIFIED, false);
                    Platform::set_preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, true);
                    (QueueStatus::ApiKeyInvalid.localization_key(), 3)
                }
                Err(error @ (Failure::RateLimit(_) | Failure::RateLimitedWithoutDelay)) => (
                    QueueStatus::RateLimited.localization_key(),
                    worker.pause_seconds(error),
                ),
                Err(Failure::MissingKey | Failure::Keychain | Failure::Model) => {
                    (QueueStatus::MissingKey.localization_key(), 10)
                }
                Err(error) => {
                    let st = if error == Failure::Offline {
                        QueueStatus::Offline
                    } else {
                        QueueStatus::ServiceUnavailable
                    };
                    (st.localization_key(), worker.pause_seconds(error))
                }
            };
            let saved = !stale && worker.saved();
            if cx
                .update(|app| {
                    let status_changed = !stale && status(app) != status_key;
                    if !status_changed && !saved && usage.is_none() {
                        return;
                    }
                    if status_changed {
                        app.global::<Status>().0.set(status_key);
                    }
                    for handle in app
                        .windows()
                        .into_iter()
                        .filter_map(|w| w.downcast::<ManagementWindow>())
                    {
                        let _ = handle.update(app, |m, _, cx| {
                            if m.database != path {
                                return;
                            }
                            let usage_changed = usage.is_some() && m.intelligence.usage != usage;
                            if usage_changed {
                                m.intelligence.usage = usage;
                            }
                            if saved {
                                m.refresh(cx);
                            }
                            if status_changed || saved || usage_changed {
                                cx.notify();
                            }
                        });
                    }
                })
                .is_err()
            {
                break;
            }
            for _ in 0..delay {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if version != revision() || wake != WAKE.load(Ordering::SeqCst) {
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
    if !super::credentials::in_fixture_process() {
        return;
    }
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
    for key in [
        Pref::CLASSIFICATION_ENABLED,
        Pref::CLASSIFICATION_HAS_SHOWN_DISCLOSURE,
        Pref::CLASSIFICATION_ENABLED_SINCE,
        Pref::CLASSIFICATION_KEY_REJECTED,
    ] {
        Platform::remove_preference(key);
    }
}
