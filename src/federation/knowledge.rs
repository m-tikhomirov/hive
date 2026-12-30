//! A peer request carries qualified provenance, never a service path or credential.
use super::id::{Id, Kind};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Right {
    Search,
    Get,
    Capture,
    Append,
    Put,
}
impl Right {
    #[cfg(feature = "comb")]
    pub fn tool(self) -> &'static str {
        match self {
            Self::Search => "comb_search",
            Self::Get => "comb_get",
            Self::Capture => "comb_capture",
            Self::Append => "comb_append",
            Self::Put => "comb_put",
        }
    }
    #[cfg(feature = "comb")]
    pub fn from_tool(name: &str) -> Option<Self> {
        [
            Self::Search,
            Self::Get,
            Self::Capture,
            Self::Append,
            Self::Put,
        ]
        .into_iter()
        .find(|r| r.tool() == name)
    }
    #[cfg(feature = "comb")]
    pub fn writes(self) -> bool {
        matches!(self, Self::Capture | Self::Append | Self::Put)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Access {
    pub comb_id: Id,
    pub role: String,
    pub allow: Vec<Right>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Grant {
    pub peer: i64,
    #[serde(flatten)]
    pub access: Access,
}
impl Access {
    pub fn valid(&self) -> bool {
        self.comb_id.kind == Kind::Comb
            && !self.role.is_empty()
            && self.role.len() <= 128
            && !self.allow.is_empty()
            && self.allow.len() <= 5
            && self
                .allow
                .iter()
                .enumerate()
                .all(|(i, r)| !self.allow[..i].contains(r))
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Claim {
    pub agent: Id,
    pub execution: Id,
    pub turn: Id,
    pub role: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Call {
    pub comb_id: Id,
    pub claim: Claim,
    pub right: Right,
    pub operation: Option<Id>,
    pub arguments: Value,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case", tag = "status")]
pub(crate) enum Outcome {
    Success { value: Value },
    Conflict,
    Busy,
    Capacity,
    Forbidden,
    Missing,
    Invalid,
    Unavailable,
    ResultTooLarge,
    Uncertain,
    Removed,
}
