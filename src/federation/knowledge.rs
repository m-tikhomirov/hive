//! A peer request carries qualified provenance, never a service path or credential.
use super::id::Id;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Right {
    Search,
    Get,
    Graph,
    GraphQuery,
    List,
    Links,
    Backlinks,
    Capture,
    Append,
    Put,
    Promote,
    Consolidate,
    Decide,
}
impl Right {
    #[cfg(feature = "comb")]
    pub fn tool(self) -> &'static str {
        match self {
            Self::Search => "comb_search",
            Self::Get => "comb_get",
            Self::Graph => "comb_graph",
            Self::GraphQuery => "comb_graph_query",
            Self::List => "comb_list",
            Self::Links => "comb_links",
            Self::Backlinks => "comb_backlinks",
            Self::Capture => "comb_capture",
            Self::Append => "comb_append",
            Self::Put => "comb_put",
            Self::Promote => "comb_promote",
            Self::Decide => "comb_decide",
            Self::Consolidate => "comb_consolidate",
        }
    }
    #[cfg(feature = "comb")]
    pub fn from_tool(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|r| r.tool() == name)
    }
    #[cfg(feature = "comb")]
    pub const ALL: &'static [Self] = &[
        Self::Search,
        Self::Get,
        Self::Graph,
        Self::GraphQuery,
        Self::List,
        Self::Links,
        Self::Backlinks,
        Self::Capture,
        Self::Append,
        Self::Put,
        Self::Promote,
        Self::Consolidate,
        Self::Decide,
    ];
    #[cfg(feature = "comb")]
    pub fn writes(self) -> bool {
        matches!(
            self,
            Self::Capture
                | Self::Append
                | Self::Put
                | Self::Promote
                | Self::Consolidate
                | Self::Decide
        )
    }
}
#[cfg(feature = "comb")]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Access {
    pub name: String,
    pub comb_id: Id,
    pub role: Option<String>,
    pub allow: Vec<Right>,
    pub requires_reviewer: Vec<Right>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Claim {
    pub agent: Id,
    pub execution: Id,
    pub turn: Id,
    pub role: Option<String>,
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
    ReadError { error: Value },
    WriteError { error: Value },
    ReviewerRequired,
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
