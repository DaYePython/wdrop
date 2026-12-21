use super::{
    Platform, Pref,
    catalog::{Catalog, CatalogExt},
    enabled,
};
use std::path::Path;
use wdrop_domain::{ClassificationPlan, ClassificationScope};
use wdrop_intelligence::build_classification_scope;
use wdrop_persistence::{ClassificationStore, PersistenceError};

pub(super) use wdrop_intelligence::CLASSIFICATION_ZONES as ZONES;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Scope(pub ClassificationScope);

impl Scope {
    pub fn load() -> Self {
        let start = Platform::preference_double(Pref::CLASSIFICATION_ENABLED_SINCE, 0.);
        let zone_flags = ZONES.map(|(_, key, since_key)| {
            let included = Platform::preference_bool(key, key != Pref::CLASSIFICATION_CLIPBOARD);
            let since = Platform::preference_double(since_key, 0.);
            (included, since)
        });
        Self(build_classification_scope(
            start,
            zone_flags,
            Platform::clipboard_preferences().clipboard_ignored_apps,
            Platform::preference_integer(Pref::CLASSIFICATION_EXCERPT_LENGTH, 4_000),
            epoch(),
        ))
    }

    pub fn current(&self) -> bool {
        enabled() && self.0 == Self::load().0
    }
}

pub(super) fn open(path: &Path, write: bool) -> Result<ClassificationStore, PersistenceError> {
    if write {
        ClassificationStore::open(path)
    } else {
        ClassificationStore::open_read_only(path)
    }
}

pub(crate) fn epoch() -> i64 {
    Platform::preference_integer(Pref::CLASSIFICATION_REQUEST_EPOCH, 0)
}

pub(in crate::management) struct Plan {
    pub ids: Vec<Vec<u8>>,
    pub estimate: usize,
    pub redo: bool,
    pub(super) scope: Scope,
}

pub(super) fn plan(path: &Path, scope: Scope, redo: bool) -> Result<Plan, PersistenceError> {
    let overhead = Catalog::load().plan_token_overhead();
    let plan = ClassificationStore::plan(path, scope.0.clone(), redo, overhead)?;
    Ok(Plan {
        ids: plan.ids,
        estimate: plan.estimate,
        redo: plan.redo,
        scope,
    })
}

pub(super) fn enqueue(path: &Path, plan: &Plan) -> Result<usize, PersistenceError> {
    let mut store = ClassificationStore::open(path)?;
    let domain = ClassificationPlan {
        ids: plan.ids.clone(),
        estimate: plan.estimate,
        redo: plan.redo,
        scope: plan.scope.0.clone(),
    };
    let count = store.enqueue(&domain, || plan.scope.current())?;
    if count > 0 {
        super::queue::wake();
    }
    Ok(count)
}

pub(super) fn cancel(
    store: &ClassificationStore,
    zone: Option<&str>,
) -> Result<(), PersistenceError> {
    store.cancel(zone)
}

pub(super) fn count(path: &Path, key: Option<&str>) -> Result<usize, PersistenceError> {
    ClassificationStore::open_read_only(path)?.count(key)
}

pub(super) fn clear(path: &Path, key: Option<&str>) -> Result<(), PersistenceError> {
    let mut store = ClassificationStore::open(path)?;
    store.clear(key)
}

pub(super) fn usage(path: &Path) -> Result<(i64, i64, i64), PersistenceError> {
    let usage = ClassificationStore::open_read_only(path)?.usage()?;
    Ok((
        usage.requests,
        usage.input_tokens,
        usage.unreported_requests,
    ))
}
