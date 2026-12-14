use super::*;
use client::Decision;
use std::{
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

struct Status(&'static str);
impl gpui::Global for Status {}

pub(super) fn status(app: &App) -> &'static str {
    app.try_global::<Status>().map_or("Working", |s| s.0)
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
    pending: Option<Pending>,
}

impl Worker {
    fn tick(&mut self, path: &Path) -> Result<bool, Failure> {
        if !enabled() || Mac::preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, false) {
            self.pending = None;
            return Ok(false);
        }
        let version = revision();
        let scope = db::Scope::load();
        let db = db::open(path, true)?;
        if self.pending.is_none() {
            let Some(mut item) = db::next(&db, &scope)? else {
                return Ok(false);
            };
            let choices = Catalog::load().automatic();
            let cutoff = threshold();
            let answer = if let Some(found) = db::reuse(&db, &item, &choices)? {
                Some(found)
            } else {
                let settings = Settings::load(Provider::selected(false));
                let client = settings.connect()?;
                if !scope.current() || revision() != version {
                    return Ok(false);
                }
                // Keychain access can block while the user unlocks it. Read the eligible row again.
                let Some(current) = db::next(&db, &scope)? else {
                    return Ok(false);
                };
                item = current;
                let mut response = client.decide(path, &item.state, &choices);
                if matches!(&response, Err(Failure::Length))
                    && scope.current()
                    && revision() == version
                    && let Some(current) = db::next(&db, &scope)?
                    && current.id == item.id
                    && current.state == item.state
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
                Ok(progress) => {
                    backoff = 1;
                    ("Working", if progress { 0 } else { 3 })
                }
                Err(Failure::InvalidKey) => {
                    Mac::set_preference_bool(Pref::CLASSIFICATION_KEY_VERIFIED, false);
                    Mac::set_preference_bool(Pref::CLASSIFICATION_KEY_REJECTED, true);
                    ("API key is invalid", 3)
                }
                Err(Failure::RateLimit(delay)) => {
                    ("Too many requests, retrying later", delay.clamp(1, 300))
                }
                Err(Failure::MissingKey | Failure::Keychain) => ("Not set up: add an API key", 10),
                Err(_) => {
                    backoff = (backoff * 2).min(300);
                    ("Service unavailable, retrying later", backoff)
                }
            };
            let saved = matches!(result, Ok(true));
            if cx
                .update(|app| {
                    if status(app) == status_key && !saved {
                        return;
                    }
                    app.set_global(Status(status_key));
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
