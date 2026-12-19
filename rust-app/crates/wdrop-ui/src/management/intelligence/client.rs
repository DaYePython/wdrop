use super::{Platform, Pref, catalog::CatalogExt};
use std::path::Path;
use wdrop_intelligence::{self as core, Client as CoreClient, MIGRATED_SERVICE_SETTINGS_KEY};

pub(super) type Failure = core::Failure;
pub(super) type Provider = core::Provider;

pub(super) fn migrate() {
    if Platform::preference_bool(MIGRATED_SERVICE_SETTINGS_KEY, false) {
        return;
    }
    let fields = selected_provider(false).fields();
    if !Platform::has_preference_fields(fields) {
        let old_model = Platform::preference_string(Pref::CLASSIFICATION_MODEL, "");
        let old_url = Platform::preference_string(Pref::CLASSIFICATION_BASE_URL, "");
        Platform::set_preference_fields(fields, &old_model, &old_url);
    }
    Platform::set_preference_bool(MIGRATED_SERVICE_SETTINGS_KEY, true);
}

pub(super) fn selected_provider(general: bool) -> Provider {
    let key = if general {
        Pref::GENERAL_MODEL_PROVIDER
    } else {
        Pref::CLASSIFICATION_PROVIDER
    };
    Provider::selected(general, &Platform::preference_string(key, ""))
}

pub(super) fn select_provider(provider: Provider) {
    let key = if provider.general() {
        Pref::GENERAL_MODEL_PROVIDER
    } else {
        Pref::CLASSIFICATION_PROVIDER
    };
    Platform::set_preference_string(key, provider.preference_value());
}

pub(super) fn read_key(provider: Provider) -> Result<Option<String>, Failure> {
    super::credentials::read(provider)
}

pub(super) fn store_key(provider: Provider, value: Option<&str>) -> Result<(), Failure> {
    match value {
        Some(key) => super::credentials::save(provider, key),
        None => super::credentials::delete(provider),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Settings {
    pub inner: core::Settings,
}

impl Settings {
    pub fn load(provider: Provider) -> Self {
        let (model, url) = Platform::preference_fields(provider.fields());
        Self {
            inner: core::Settings::load(provider, model, url),
        }
    }

    pub fn provider(&self) -> Provider {
        self.inner.provider
    }

    pub fn raw_model(&self) -> &str {
        &self.inner.model
    }

    pub fn raw_url(&self) -> &str {
        &self.inner.url
    }

    pub fn set_model(&mut self, value: String) {
        self.inner.model = value;
    }

    pub fn set_url(&mut self, value: String) {
        self.inner.url = value;
    }

    pub fn model(&self) -> &str {
        self.inner.model()
    }

    pub fn url(&self) -> &str {
        self.inner.url()
    }

    pub fn valid(&self) -> bool {
        self.inner.valid()
    }

    pub fn connect(&self) -> Result<CoreClient, Failure> {
        let key = read_key(self.provider())?.ok_or(Failure::MissingKey)?;
        self.inner.connect(&key)
    }

    pub fn test(&self, database: &Path) -> Result<Option<String>, Failure> {
        self.connect()?
            .test_connection_with_catalog(database, &core::Catalog::load())
    }

    pub fn models(&self) -> Result<Vec<String>, Failure> {
        self.connect()?.models()
    }
}
