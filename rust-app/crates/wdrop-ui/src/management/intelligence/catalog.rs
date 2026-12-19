use super::Platform;
use wdrop_domain::PreferenceKey as Pref;

pub(super) use wdrop_intelligence::{Catalog, manual_only};

pub(crate) trait CatalogExt {
    fn load() -> Self;
    fn save(&self);
}

impl CatalogExt for Catalog {
    fn load() -> Self {
        Catalog::from_preference(
            Platform::preference_data(Pref::CLASSIFICATION_CATEGORIES).as_deref(),
        )
    }

    fn save(&self) {
        Platform::set_preference_data(Pref::CLASSIFICATION_CATEGORIES, &self.to_preference());
    }
}
