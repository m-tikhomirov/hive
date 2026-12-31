//! A project resolves to a local working tree, role set and sandbox ceiling.
use super::id::{Id, valid_slot};
use crate::{
    config::{Config, Sandbox},
    runtime::api::RespondArgs,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Policy {
    pub comb_targets: Vec<super::knowledge::Access>,
    pub comb_exports: Vec<super::knowledge::Grant>,
    pub projects: BTreeMap<String, Project>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Project {
    pub cwd: PathBuf,
    pub roles: Vec<String>,
    pub sandbox: Sandbox,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Permission {
    Interrupt,
    Stop,
    Resume,
    Terminate,
}
impl Policy {
    pub fn valid(&self, config: &Config) -> bool {
        let valid = |s: &str| {
            !s.is_empty()
                && s.len() <= 64
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        };
        self.comb_targets.len() <= 128
            && self.comb_exports.len() <= 512
            && self.comb_targets.iter().enumerate().all(|(i, g)| {
                g.valid()
                    && config.roles.contains_key(&g.role)
                    && self.comb_targets[..i]
                        .iter()
                        .all(|p| p.role != g.role || p.comb_id != g.comb_id)
            })
            && self
                .comb_exports
                .iter()
                .all(|g| valid_slot(g.peer) && g.access.valid())
            && self.projects.iter().all(|(name, p)| {
                valid(name)
                    && p.cwd.is_absolute()
                    && !p.roles.is_empty()
                    && p.roles.iter().all(|r| config.roles.contains_key(r))
            })
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub(crate) enum Change {
    Spawn {
        project: String,
        role: String,
        body: String,
        name: Option<String>,
        sandbox: Option<Sandbox>,
    },
    Control {
        target: Id,
        action: Permission,
    },
    Respond {
        args: RespondArgs,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Intent {
    pub agent: Option<Id>,
    pub ceiling: Sandbox,
    pub change: Change,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Token {
    pub id: Id,
    pub nonce: String,
    pub digest: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, tag = "op", rename_all = "snake_case")]
pub(crate) enum Operation {
    Prepare {
        digest: String,
        intent: Intent,
    },
    Apply {
        token: Token,
        intent: Intent,
    },
    Seal {
        token: Token,
    },
    Status {
        target: Id,
    },
    Attach {
        target: Id,
        after: Option<u64>,
        before: Option<u64>,
        limit: u64,
    },
    History {
        target: Id,
        after: i64,
        limit: i64,
    },
    Approvals {
        target: Id,
        all: bool,
        limit: i64,
        after: Option<(i64, Id)>,
    },
    Approval {
        id: Id,
    },
    Output {
        id: Id,
        offset: u64,
        limit: u64,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Refusal {
    Denied,
    Stale,
    NoTurn,
    InvalidResponse,
    Closed,
    Busy,
    Releasing,
    Capacity,
    Completed,
    Unavailable,
    Invalid,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, tag = "outcome", rename_all = "snake_case")]
pub(crate) enum Decision {
    Refused {
        reason: Refusal,
    },
    Spawned {
        agent_id: Id,
        message_id: Id,
    },
    Control {
        agent_id: Id,
        action: Permission,
    },
    Answered {
        approval_id: Id,
        recipient: Id,
        message_id: Option<Id>,
    },
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, tag = "state", rename_all = "snake_case")]
pub(crate) enum Reply {
    ClosedApproval,
    Prepared {
        nonce: String,
    },
    Decided {
        token: Token,
        decision: Box<Decision>,
    },
    View {
        value: serde_json::Value,
    },
}
