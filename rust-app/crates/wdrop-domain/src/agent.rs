use crate::Zone;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentDecision {
    Allowed,
    Denied,
}

impl AgentDecision {
    pub const fn as_db_value(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::Denied => "denied",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "allowed" => Some(Self::Allowed),
            "denied" => Some(Self::Denied),
            _ => None,
        }
    }
}

fn all_zones() -> BTreeSet<Zone> {
    [Zone::Clipboard, Zone::Shelf, Zone::Library]
        .into_iter()
        .collect()
}

fn default_may_write() -> bool {
    true
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentClientAccess {
    #[serde(default = "all_zones")]
    pub read_zones: BTreeSet<Zone>,
    #[serde(default = "default_may_write")]
    pub may_write: bool,
}

impl Default for AgentClientAccess {
    fn default() -> Self {
        Self {
            read_zones: all_zones(),
            may_write: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentClientRecord {
    pub client_key: String,
    pub display_name: String,
    pub signing_identifier: Option<String>,
    pub executable_path: Option<String>,
    pub decision: Option<AgentDecision>,
    pub access: Option<AgentClientAccess>,
    pub first_seen_at: f64,
    pub last_call_at: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentActivityRecord {
    pub row_id: Option<i64>,
    pub client_key: String,
    pub client_name: Option<String>,
    pub occurred_at: f64,
    pub tool: String,
    pub outcome: String,
    pub item_ids: Vec<Uuid>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AgentActivityItemStatus {
    Available(String),
    Deleted,
    Sensitive,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentActivityItem {
    pub id: Uuid,
    pub status: AgentActivityItemStatus,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentActivityEntry {
    pub record: AgentActivityRecord,
    pub items: Vec<AgentActivityItem>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentVisibility {
    pub zones: Option<BTreeSet<Zone>>,
    pub clipboard_since: Option<f64>,
    pub excluded_apps: BTreeSet<String>,
    pub excluded_collections: BTreeSet<Uuid>,
}

impl AgentVisibility {
    pub fn all() -> Self {
        Self {
            zones: None,
            clipboard_since: None,
            excluded_apps: BTreeSet::new(),
            excluded_collections: BTreeSet::new(),
        }
    }

    pub fn limited(&self, access: &AgentClientAccess) -> Self {
        let zones = Some(match &self.zones {
            Some(zones) => zones
                .intersection(&access.read_zones)
                .copied()
                .collect::<BTreeSet<_>>(),
            None => access.read_zones.clone(),
        });
        Self {
            zones,
            ..self.clone()
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentSearchConstraints {
    pub visibility: AgentVisibility,
    pub source_app: Option<String>,
    pub category_keys: Vec<String>,
    pub until: Option<f64>,
    pub before: Option<(f64, i64)>,
    pub offset: u32,
}
