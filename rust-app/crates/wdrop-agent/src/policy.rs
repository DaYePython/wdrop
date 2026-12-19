use std::collections::BTreeSet;
use uuid::Uuid;
use wdrop_domain::{AgentClientAccess, AgentVisibility, Zone};

#[derive(Clone, Debug)]
pub struct AgentSettings {
    pub enabled: bool,
    pub zones: BTreeSet<Zone>,
    pub clipboard_hours: i64,
    pub may_write: bool,
    pub large_file_threshold: i64,
    pub converts_references_when_pinning: bool,
    pub excluded_apps: BTreeSet<String>,
    pub excluded_collections: BTreeSet<Uuid>,
}

impl Default for AgentSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            zones: [Zone::Shelf, Zone::Library].into_iter().collect(),
            clipboard_hours: 24,
            may_write: false,
            large_file_threshold: 1_073_741_824,
            converts_references_when_pinning: true,
            excluded_apps: BTreeSet::new(),
            excluded_collections: BTreeSet::new(),
        }
    }
}

impl AgentSettings {
    pub fn normalized_clipboard_hours(&self) -> i64 {
        if [0, 1, 24, 168].contains(&self.clipboard_hours) {
            self.clipboard_hours
        } else {
            24
        }
    }

    pub fn visibility(&self, now: f64) -> AgentVisibility {
        let hours = self.normalized_clipboard_hours();
        AgentVisibility {
            zones: Some(self.zones.clone()),
            clipboard_since: (self.zones.contains(&Zone::Clipboard) && hours != 0)
                .then_some(now - hours as f64 * 3_600.0),
            excluded_apps: self.excluded_apps.clone(),
            excluded_collections: self.excluded_collections.clone(),
        }
    }

    pub fn limited_by(&self, access: Option<&AgentClientAccess>) -> AgentSettings {
        let Some(access) = access else {
            return self.clone();
        };
        Self {
            zones: self
                .zones
                .intersection(&access.read_zones)
                .copied()
                .collect(),
            may_write: self.may_write && access.may_write,
            ..self.clone()
        }
    }
}

pub trait AgentPolicySource: Send + Sync {
    fn settings(&self) -> AgentSettings;
}

pub trait CategoryNameSource: Send + Sync {
    fn names(&self) -> std::collections::BTreeMap<String, Vec<String>>;
}

pub trait Clock: Send + Sync {
    fn now_seconds(&self) -> f64;
}

#[derive(Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_seconds(&self) -> f64 {
        chrono::Utc::now().timestamp_millis() as f64 / 1000.0
    }
}
