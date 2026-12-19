use crate::tools::{AgentToolCall, AgentToolResult};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;
use uuid::Uuid;

pub const BRIDGE_VERSION: i32 = 1;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CallId(pub Uuid);

impl CallId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for CallId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for CallId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.to_string().to_uppercase())
    }
}

impl FromStr for CallId {
    type Err = uuid::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(value).map(Self)
    }
}

impl Serialize for CallId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for CallId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        value.parse().map_err(serde::de::Error::custom)
    }
}

/// Swift's synthesized Codable encoding for an enum with associated values is
/// externally tagged, matching serde's default enum representation.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentBridgeFrame {
    Hello {
        version: i32,
    },
    Ready {
        version: i32,
    },
    Call {
        id: CallId,
        request: AgentToolCall,
    },
    Result {
        id: CallId,
        response: AgentToolResult,
    },
    Cancel {
        id: CallId,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swift_call_requires_arguments_and_client_but_omits_absent_client_fields() {
        let mut frame = serde_json::json!({"call": {
            "id": CallId::new(),
            "request": {"tool":"list_collections", "arguments":{}, "client":{}}
        }});
        let decoded: AgentBridgeFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), frame);
        for key in ["arguments", "client"] {
            let request = frame["call"]["request"].as_object_mut().unwrap();
            let removed = request.remove(key).unwrap();
            assert!(serde_json::from_value::<AgentBridgeFrame>(frame.clone()).is_err());
            frame["call"]["request"][key] = removed;
        }
    }

    #[test]
    fn frames_match_swift_external_tagging() {
        let hello = AgentBridgeFrame::Hello { version: 1 };
        assert_eq!(
            serde_json::to_value(&hello).unwrap(),
            serde_json::json!({"hello": {"version": 1}})
        );
        let id = CallId::new();
        let cancel = AgentBridgeFrame::Cancel { id };
        let encoded = serde_json::to_value(&cancel).unwrap();
        assert!(
            encoded["cancel"]["id"]
                .as_str()
                .unwrap()
                .chars()
                .all(|c| !c.is_lowercase())
        );
        let decoded: AgentBridgeFrame = serde_json::from_value(encoded).unwrap();
        assert!(matches!(decoded, AgentBridgeFrame::Cancel { .. }));
    }
}
