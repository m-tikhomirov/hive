//! Project grants are local policy. Only qualified IDs and narrow operation
//! descriptions cross a link. Paths and provider configuration stay here.
use super::id::{Id, Kind, valid_slot};
use crate::{
    config::{Config, Sandbox},
    runtime::api::RespondArgs,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Policy {
    pub file_exports: Vec<FileExport>,
    pub file_imports: Vec<FileImport>,
    pub comb_targets: Vec<super::knowledge::Access>,
    pub comb_exports: Vec<super::knowledge::Grant>,
    pub projects: BTreeMap<String, Project>,
    pub grants: Vec<Grant>,
    pub coordinators: Vec<Grant>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FileExport {
    pub peer: i64,
    pub agent: Option<Id>,
    pub root: PathBuf,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FileImport {
    pub peer: i64,
    pub agent: Id,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Project {
    pub cwd: PathBuf,
    pub roles: Vec<String>,
    pub sandbox: Sandbox,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Grant {
    pub peer: i64,
    pub agent: Option<Id>,
    pub project: String,
    pub allow: Vec<Permission>,
    pub sandbox: Sandbox,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Permission {
    Spawn,
    Interrupt,
    Stop,
    Resume,
    Terminate,
    Respond,
    Approvals,
    Status,
    History,
    Output,
}
impl Policy {
    pub fn valid(&self, config: &Config) -> bool {
        let valid = |s: &str| {
            !s.is_empty()
                && s.len() <= 64
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        };
        let grant = |g: &Grant| {
            valid_slot(g.peer)
                && valid(&g.project)
                && !g.allow.is_empty()
                && g.agent
                    .as_ref()
                    .is_none_or(|id| id.kind == Kind::Agent && g.allow == [Permission::Spawn])
        };
        self.file_exports.len() <= 512
            && self.file_imports.len() <= 512
            && self.file_exports.iter().all(|r| {
                valid_slot(r.peer)
                    && r.agent.as_ref().is_none_or(|id| id.kind == Kind::Agent)
                    && r.root.is_absolute()
                    && r.root.parent().is_some()
                    && r.root.as_os_str().len() <= 4096
                    && r.root.components().all(|c| {
                        matches!(
                            c,
                            std::path::Component::RootDir | std::path::Component::Normal(_)
                        )
                    })
            })
            && self
                .file_imports
                .iter()
                .all(|r| valid_slot(r.peer) && r.agent.kind == Kind::Agent)
            && self.comb_targets.len() <= 128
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
            && self.grants.iter().all(|g| {
                grant(g)
                    && self.projects.contains_key(&g.project)
                    && g.agent.as_ref().is_none_or(|a| a.issuer == g.peer)
            })
            && self
                .coordinators
                .iter()
                .all(|g| grant(g) && g.agent.is_some())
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
