//! Live, owner-checked operations. A lost reply can only be looked up (or
//! sealed as refused). No control can be applied again to a later turn.
use super::*;
use crate::{
    config::{Lifetime, Sandbox},
    error::Error,
    federation::{
        mail::{Answer, Lookup},
        operations::{
            Change, Collection, Decision, Intent, Operation, Permission, Refusal, Reply, Selector,
            Token,
        },
    },
    runtime::{
        Core, api,
        domain::{Agent, DeliveryMode},
        preflight::request::Facts,
        store::Queries,
    },
};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;
mod origin;
mod owner;
mod received;
pub(super) fn check_output(id: &Id, offset: u64, limit: u64, value: &Value) -> Result<()> {
    received::check(
        &Operation::Output {
            id: id.clone(),
            offset,
            limit,
        },
        value,
    )
}
#[cfg(test)]
mod tests;
mod views;

#[derive(Debug)]
pub(crate) struct Principal {
    pub(in crate::runtime) name: String,
    peer: i64,
    token: Token,
    intent: Intent,
}

fn digest(data: &impl serde::Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(data).map_err(|e| invalid().with_source(e))?)
    ))
}
fn unpack<T: serde::de::DeserializeOwned>(s: &str) -> Result<T> {
    serde_json::from_str(s).map_err(|e| invalid().with_source(e))
}
fn packed(data: &impl serde::Serialize) -> Result<String> {
    serde_json::to_string(data).map_err(|e| invalid().with_source(e))
}
fn busy() -> Error {
    Error::daemon_unavailable(
        "Remote operation is unconfirmed. Retry on this node with the same request ID and arguments.",
    )
}
impl Shared {
    pub(super) async fn rpc(&self, peer: i64, op: Operation) -> Result<Reply> {
        let answer = self
            .probe(
                peer,
                Lookup::Operation {
                    operation: Box::new(op.clone()),
                },
            )
            .await;
        received::answer(&op, answer)
    }
    pub(in crate::runtime) async fn answer_operation(
        &self,
        peer: i64,
        op: Operation,
    ) -> Result<Answer> {
        let read = !matches!(
            op,
            Operation::Prepare { .. } | Operation::Apply { .. } | Operation::Seal { .. }
        );
        match tokio::time::timeout(std::time::Duration::from_secs(11), self.handle(peer, op)).await
        {
            Ok(Ok(reply)) => Ok(Answer::Operation(Box::new(reply))),
            Ok(Err(error)) if error.code() == "approval_closed" => {
                Ok(Answer::Operation(Box::new(Reply::ClosedApproval)))
            }
            Ok(Err(error)) => Ok(match error.code() {
                _ if let Some(selector) = Selector::agent(&error) => {
                    Answer::Operation(Box::new(Reply::SelectorRefused { selector }))
                }
                "invalid_request" | "unknown_approval" | "unknown_agent" | "unknown_artifact"
                | "agent_purged" => Answer::Denied,
                "invalid_artifact_offset" => Answer::InvalidOffset,
                "artifact_unavailable" => Answer::ArtifactUnavailable,
                _ => {
                    let failed = read
                        && !matches!(
                            error.code(),
                            "daemon_unavailable" | "daemon_stopping" | "daemon_busy"
                        );
                    tracing::warn!(name:"federation.operation_failed",peer_slot=peer,
                        phase="owner_operation",code=error.code(),
                        error=&error as &(dyn std::error::Error+'static),decision=if failed {"read_failed"} else {"unavailable"});
                    if failed {
                        Answer::ReadFailed
                    } else {
                        Answer::Unavailable
                    }
                }
            }),
            Err(cause) => {
                tracing::warn!(name:"federation.operation_failed",peer_slot=peer,
                    phase="owner_operation",code="timeout",
                    error=&cause as &(dyn std::error::Error+'static),decision="unavailable");
                Ok(Answer::Unavailable)
            }
        }
    }
    async fn handle(&self, peer: i64, op: Operation) -> Result<Reply> {
        match op {
            Operation::Prepare { intent, digest } => {
                self.with(move |core| core.atomic(|core| core.prepare_peer(peer, &intent, &digest)))
                    .await
            }
            Operation::Seal { token } => self.seal(peer, token, Refusal::Stale).await,
            Operation::Apply { token, intent } => {
                if token.digest != digest(&intent)? {
                    return Err(denied());
                }
                let key = token.clone();
                let prepared = self
                    .with(move |core| core.prepare_dispatch(peer, &key, intent))
                    .await;
                let refusal = match prepared {
                    Ok((caller, args)) => self
                        .dispatch_local(caller, token.id.to_string(), args)
                        .await
                        .err(),
                    Err(e) => Some(e),
                };
                let reason = if let Some(e) = refusal {
                    let refusal = Refusal::from_error(&e);
                    if matches!(refusal, Refusal::Unavailable) {
                        tracing::warn!(name:"federation.operation_refused", peer_slot=peer,
                            phase="owner_apply",code=e.code(),
                            error=&e as &(dyn std::error::Error+'static),decision="seal_refusal");
                    }
                    refusal
                } else {
                    // A successful commit has already recorded its decision.
                    Refusal::Stale
                };
                self.seal(peer, token, reason).await
            }
            read => {
                self.peer_reader()?
                    .directory(move |q| Scope::read(q.distributed())?.project_view(q, peer, read))
                    .await
            }
        }
    }
    async fn seal(&self, peer: i64, token: Token, reason: Refusal) -> Result<Reply> {
        self.with(move |core| {
            core.atomic(|core| {
                let scope = Scope::read(core.store().distributed())?;
                scope.verify(&token.id, peer, Kind::Operation)?;
                let decision = scope.seal(&token, reason)?;
                Ok(Reply::Decided {
                    token,
                    decision: Box::new(decision),
                })
            })
        })
        .await
    }
}
impl Scope<'_> {
    fn target(&self, q: &Queries, peer: i64, id: &Id) -> Result<Agent> {
        self.verify(id, self.slot, Kind::Agent)?;
        if peer == self.slot || !self.member(peer)? {
            return Err(denied());
        }
        let agent = q.agent(&self.local(&id.to_string(), "a")?)?;
        if agent.tool_catalog.number() < 3 {
            return Err(Refusal::Unsupported.error());
        }
        Ok(agent)
    }
}

impl Intent {
    // Preflight reveals selectors but withholds prompts and answers until
    // the origin durably binds the contact, precondition and operation ID.
    fn descriptor(&self) -> Self {
        let mut minimal = self.clone();
        minimal.files.clear();
        match &mut minimal.change {
            Change::Live { body, .. } => body.clear(),
            Change::Spawn { body, name, .. } => {
                body.clear();
                *name = None;
            }
            Change::Respond { args } => {
                args.reason = api::Input::Missing;
                args.content = api::Input::Missing;
            }
            Change::Control { .. } => {}
        }
        minimal
    }
}

// The peer sees only reviewed categories. Provider or file-system details
// and free-form diagnostics never cross the connection.
impl Refusal {
    fn from_error(error: &Error) -> Self {
        match error.code() {
            "stale_turn" => Self::StaleTurn,
            "agent_busy" if error.message() == Self::MailboxFull.error().message() => {
                Self::MailboxFull
            }
            "remote_refused" if error.message() == Self::AttachmentLimit.error().message() => {
                Self::AttachmentLimit
            }
            "unsupported_operation" => Self::Unsupported,
            "no_active_turn" => Self::NoTurn,
            "invalid_response" => Self::InvalidResponse,
            _ if matches!(error, Error::Input { input, .. } if matches!(input.field(), "/action"|"/reason"|"/content")) => {
                Self::InvalidResponse
            }
            "approval_closed" => Self::Closed,
            "agent_busy" => Self::Busy,
            "agent_releasing" => Self::Releasing,
            "agent_limit" => Self::Capacity,
            "agent_completed" | "agent_purged" => Self::Completed,
            "binding_conflict" => Self::Stale,
            "invalid_request" if error.message() == denied().message() => Self::Denied,
            "invalid_request" | "invalid_path" => Self::Invalid,
            _ => Self::Unavailable,
        }
    }
    pub(super) fn error(self) -> Error {
        match self {
            Self::Unsupported => Error::unsupported_operation(
                "The owner does not support this operation for this agent or build.",
            ),
            Self::MailboxFull => Error::agent_busy(
                "Remote mailbox is full. This request ID is closed. Use a new ID after space is available.",
            ),
            Self::AttachmentLimit => Error::remote_refused(
                "Remote attachment limit reached. This request ID is closed. Use a new ID after freeing space.",
            ),
            Self::StaleTurn => {
                Error::stale_turn("The steering target is no longer the active turn.")
            }
            Self::NoTurn => Error::no_active_turn(
                "There is no active turn. This request ID is closed. Use a new ID for a new attempt.",
            ),
            Self::Closed => Error::approval_closed(
                "This approval is no longer pending. This request ID is closed. Use a new ID for a new attempt.",
            ),
            Self::InvalidResponse => Error::invalid_response(
                "Approval response does not match its action, form schema or size limits. This request ID is closed. Use a new ID for a new attempt.",
            ),
            Self::Capacity => Error::agent_limit(
                "Agent capacity is exhausted. This request ID is closed. Use a new ID for a new attempt.",
            ),
            Self::Releasing => Error::agent_releasing(
                "Wait for the prior execution to release ownership. This request ID is closed. Use a new ID for a new attempt.",
            ),
            Self::Busy => Error::agent_busy(
                "Wait for the current transition to finish. This request ID is closed. Use a new ID for a new attempt.",
            ),
            Self::Completed => Error::agent_completed(
                "This agent has ended. This request ID is closed. Use a new ID for a new attempt.",
            ),
            Self::Denied => Error::invalid_request(
                "The remote operation is no longer permitted. This request ID is closed. Use a new ID for a new attempt.",
            ),
            Self::Stale => Error::binding_conflict(
                "The operation expired or its preconditions changed. This request ID is closed. Use a new ID for a new attempt.",
            ),
            Self::Invalid => Error::invalid_request(
                "The owner rejected these arguments. This request ID is closed. Use a new ID for a new attempt.",
            ),
            Self::Unavailable => Error::remote_refused(
                "The owner could not complete this operation. This request ID is closed. Use a new ID for a new attempt.",
            ),
        }
    }
}

impl Selector {
    fn agent(error: &Error) -> Option<Self> {
        match error.code() {
            "unknown_agent" => Some(Self::UnknownAgent),
            "agent_purged" => Some(Self::PurgedAgent),
            "unsupported_operation" => Some(Self::Unsupported),
            _ => None,
        }
    }
    fn error(self) -> Error {
        use hive_input::Code;
        match self {
            Self::Project => Op::Spawn.error(
                Code::InvalidValue,
                "/project",
                "a project listed on the selected node by hivectl nodes",
            ),
            Self::Role => Op::Spawn.error(
                Code::InvalidValue,
                "/role",
                "a role listed for that project by hivectl nodes",
            ),
            Self::Sandbox => Op::Spawn.error(
                Code::InvalidValue,
                "/sandbox",
                "a sandbox no wider than the remote project and caller allow",
            ),
            Self::DefaultSandbox => Error::config_invalid(
                "The remote role default exceeds the sandbox ceiling. Set a narrower sandbox or change the owner configuration.",
            ),
            Self::UnknownAgent => Error::unknown_agent("No agent has this ID."),
            Self::PurgedAgent => Error::agent_purged("This agent was permanently purged."),
            Self::Unsupported => Refusal::Unsupported.error(),
        }
    }
    fn for_operation(self, op: &Operation) -> Error {
        use Selector::{
            DefaultSandbox, Project, PurgedAgent, Role, Sandbox, UnknownAgent, Unsupported,
        };
        let applies = match op {
            Operation::Prepare { intent, .. } => match &intent.change {
                Change::Spawn { sandbox, .. } => {
                    matches!(self, Project | Role)
                        || (sandbox.is_some() && matches!(self, Sandbox))
                        || (sandbox.is_none() && matches!(self, DefaultSandbox))
                }
                Change::Control { .. } | Change::Live { .. } => {
                    matches!(self, UnknownAgent | PurgedAgent | Unsupported)
                }
                Change::Respond { .. } => false,
            },
            Operation::Status { .. }
            | Operation::History { .. }
            | Operation::Attach { .. }
            | Operation::Approvals { .. } => {
                matches!(self, UnknownAgent | PurgedAgent | Unsupported)
            }
            _ => false,
        };
        if applies { self.error() } else { denied() }
    }
}
