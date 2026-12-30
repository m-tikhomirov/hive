//! Live, owner-checked operations. A lost reply can only be looked up (or
//! sealed as refused). No control can be applied again to a later turn.
use super::*;
use crate::{
    config::{Lifetime, Sandbox},
    error::Error,
    federation::{
        mail::{Answer, Lookup},
        operations::{
            Change, Decision, Intent, Operation, Permission, Policy, Refusal, Reply, Token,
        },
    },
    runtime::{Core, api, domain::Agent, preflight::request::Facts, store::Queries},
};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;
mod origin;
mod owner;
mod received;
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
        let may_commit = matches!(op, Operation::Apply { .. } | Operation::Seal { .. });
        let read = if may_commit || matches!(op, Operation::Prepare { .. }) {
            None
        } else {
            Some(op.clone())
        };
        match self
            .probe(
                peer,
                Lookup::Operation {
                    operation: Box::new(op),
                },
            )
            .await
        {
            Some(Answer::Operation(reply)) => match *reply {
                Reply::View { value } if !may_commit => {
                    received::check(read.as_ref().ok_or_else(denied)?, &value)?;
                    Ok(Reply::View { value })
                }
                Reply::ClosedApproval if !may_commit => Err(Error::approval_closed(
                    "This approval is no longer pending.",
                )),
                result => Ok(result),
            },
            Some(Answer::ReadFailed) if !may_commit => Err(Error::remote_read_failed(
                "The owner could not read the requested data. Check the owner daemon logs.",
            )),
            Some(Answer::Denied) => Err(denied()),
            Some(Answer::InvalidOffset) => Err(Error::invalid_artifact_offset(
                "Offset must start at a UTF-8 boundary.",
            )),
            Some(Answer::ArtifactUnavailable) => Err(Error::artifact_unavailable(
                "Artifact length or requested offset is invalid.",
            )),
            _ if may_commit => Err(busy()),
            _ => Err(Error::daemon_unavailable(
                "The remote owner is unavailable.",
            )),
        }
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
                let policy = self
                    .with(|core| Ok(core.config().distributed.clone()))
                    .await?;
                self.peer_reader()?
                    .directory(move |q| {
                        Scope::read(q.distributed())?.project_view(q, &policy, peer, read)
                    })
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
    fn operator(&self, peer: i64) -> Result<bool> {
        self.db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM dh_peers WHERE slot=?1 AND operator=1)",
                [peer],
                |r| r.get(0),
            )
            .runtime()
    }
    fn target(&self, q: &Queries, peer: i64, id: &Id) -> Result<Agent> {
        self.verify(id, self.slot, Kind::Agent)?;
        let local = self.local(&id.to_string(), "a")?;
        if !self
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM dh_exports WHERE audience=?1 AND agent=?2)",
                params![peer, local],
                |r| r.get::<_, bool>(0),
            )
            .runtime()?
        {
            return Err(denied());
        }
        q.agent(&local)
    }
    fn permits(
        &self,
        policy: &Policy,
        peer: i64,
        agent: &Agent,
        right: Permission,
    ) -> Result<bool> {
        Ok(self.operator(peer)?
            && policy.grants.iter().any(|g| {
                g.peer == peer
                    && g.agent.is_none()
                    && g.allow.contains(&right)
                    && policy.projects.get(&g.project).is_some_and(|p| {
                        p.cwd == agent.cwd
                            && agent.role.as_ref().is_some_and(|r| p.roles.contains(r))
                            && p.sandbox.permits_child(agent.sandbox)
                            && g.sandbox.permits_child(agent.sandbox)
                    })
            }))
    }
    fn allowed(&self, policy: &Policy, peer: i64, agent: &Agent, right: Permission) -> Result<()> {
        if self.permits(policy, peer, agent, right)? {
            Ok(())
        } else {
            Err(denied())
        }
    }
}

impl Intent {
    // Preflight reveals selectors but withholds prompts and answers until
    // the origin durably binds the contact, precondition and operation ID.
    fn descriptor(&self) -> Self {
        let mut minimal = self.clone();
        match &mut minimal.change {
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
            "no_active_turn" => Self::NoTurn,
            "invalid_response" => Self::InvalidResponse,
            _ if matches!(error, Error::Input { input, .. } if matches!(input.field(), "/action"|"/reason"|"/content")) => {
                Self::InvalidResponse
            }
            "approval_closed" => Self::Closed,
            "agent_busy" => Self::Busy,
            "agent_releasing" => Self::Releasing,
            "agent_limit" => Self::Capacity,
            "agent_completed" => Self::Completed,
            "binding_conflict" => Self::Stale,
            "invalid_request" if error.message() == denied().message() => Self::Denied,
            "invalid_request" | "invalid_path" => Self::Invalid,
            _ => Self::Unavailable,
        }
    }
    fn error(self) -> Error {
        match self {
            Self::NoTurn => Error::no_active_turn(
                "No active turn to interrupt. This request ID is closed. Use a new ID for a new attempt.",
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
