//! The Comb commit is outside Hive's transaction. Record every attempt first,
//! then rely on the service's durable receipt under the original attribution.
use super::*;
use comb_protocol::service::{auth::Claim as LocalClaim, client, export::Binding};
use std::{
    os::fd::AsFd,
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicU8, Ordering},
    time::Duration,
};

// An identical retry may arrive on a new link before an old call
// finishes. Serialize only the same operation, including through settlement.
#[derive(Default)]
pub(in crate::runtime) struct CombOperations(
    tokio::sync::Mutex<std::collections::HashMap<Id, std::sync::Weak<tokio::sync::Mutex<()>>>>,
);
impl CombOperations {
    async fn lock(&self, id: &Id) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut entries = self.0.lock().await;
            entries.retain(|_, v| v.strong_count() != 0);
            let entry = entries.entry(id.clone()).or_default();
            entry.upgrade().unwrap_or_else(|| {
                let lock = std::sync::Arc::default();
                *entry = std::sync::Arc::downgrade(&lock);
                lock
            })
        };
        lock.lock_owned().await
    }
}
struct Admission {
    record: PathBuf,
    binding: Binding,
    earlier_uncertainty: bool,
    attempt: i64,
    prior: Option<Outcome>,
}
impl Scope<'_> {
    fn admit_knowledge(&self, peer: i64, call: &Call) -> Result<Admission> {
        self.verify(&call.comb_id, self.slot, Kind::Comb)?;
        self.verify(&call.claim.agent, peer, Kind::Agent)?;
        self.verify(&call.claim.execution, peer, Kind::Execution)?;
        self.verify(&call.claim.turn, peer, Kind::Turn)?;
        if call.operation.is_some() != call.right.writes()
            || call
                .claim
                .role
                .as_ref()
                .is_some_and(|role| role.is_empty() || role.len() > 128)
            || !self
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM dh_peers WHERE slot=?1 AND operator=0)",
                    [peer],
                    |r| r.get::<_, bool>(0),
                )
                .runtime()?
        {
            return Err(denied());
        }
        let (record, registration) = self
            .db
            .query_row(
                "SELECT registration,binding FROM dh_knowledge_roots WHERE id=?1 AND retired=0",
                [call.comb_id.to_string()],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .runtime()?
            .ok_or_else(denied)?;
        let admitted = Admission {
            record: record.into(),
            binding: decode(&registration)?,
            earlier_uncertainty: false,
            attempt: 0,
            prior: None,
        };
        if admitted.binding.export != call.comb_id.to_string() {
            return Err(denied());
        }
        self.track_submission(peer, call, &registration, admitted)
    }
    fn track_submission(
        &self,
        peer: i64,
        call: &Call,
        registration: &str,
        mut admitted: Admission,
    ) -> Result<Admission> {
        if let Some(op) = &call.operation {
            self.verify(op, peer, Kind::Operation)?;
            let key = op.to_string();
            let request = encode(call)?;
            let hash = digest(&(registration, call))?;
            let previous=self.db.query_row("SELECT digest,attempts,decision FROM dh_knowledge_writes WHERE operation=?1 AND peer=?2",params![key,peer],
                |r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,Option<String>>(2)?))).optional().runtime()?;
            let previous_attempt = if let Some((saved, attempts, decision)) = previous {
                if saved != hash {
                    return Err(conflict());
                }
                let pending = decision.is_none();
                if let Some(v) = decision {
                    let outcome: Outcome = decode(&v)?;
                    match outcome {
                        Outcome::Conflict
                        | Outcome::Removed
                        | Outcome::Invalid
                        | Outcome::WriteError { .. } => {
                            admitted.prior = Some(outcome);
                            return Ok(admitted);
                        }
                        Outcome::Success { .. } => {
                            // Re-query the original receipt. Never replace a
                            // committed record with a quota-consuming intent.
                            admitted.earlier_uncertainty = true;
                            return Ok(admitted);
                        }
                        _ => {}
                    }
                } else {
                    admitted.earlier_uncertainty = true;
                }
                Some((attempts, pending))
            } else {
                None
            };
            // Limit payload retention for outstanding submissions, not
            // lifetime operations. Replays of an unresolved key always fit.
            if !matches!(previous_attempt,Some((_,true))) && self.db.query_row(
                "SELECT (SELECT count(*) FROM dh_knowledge_writes WHERE peer=?1 AND request IS NOT NULL)>=4096
                OR (SELECT count(*) FROM dh_knowledge_writes WHERE request IS NOT NULL)>=32768",
                [peer], |r|r.get::<_,bool>(0)).runtime()? {
                    admitted.prior=Some(Outcome::Capacity);
                    return Ok(admitted)
            }
            admitted.attempt = previous_attempt
                .map_or(0, |p| p.0)
                .checked_add(1)
                .ok_or_else(invalid)?;
            if self.db.execute("INSERT INTO dh_knowledge_writes(operation,peer,binding,digest,request,attempts)
                VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(operation) DO UPDATE SET attempts=excluded.attempts,
                request=excluded.request,decision=NULL WHERE peer=excluded.peer AND digest=excluded.digest",
                params![key,peer,call.comb_id.to_string(),hash,request,admitted.attempt]).runtime()? != 1 {return Err(conflict())}
        }
        Ok(admitted)
    }
}
fn parse(call: &Call) -> Result<comb_protocol::service::Operation> {
    if !call.arguments.is_object()
        || !request_fits(call)
        || call.arguments.get("request_id").is_some()
    {
        return Err(denied());
    }
    let mut args = call.arguments.clone();
    if let Some(op) = &call.operation {
        args["request_id"] = json!(op);
    }
    let op = mcp::operation(call.right.tool(), args, None).map_err(|e| denied().with_source(e))?;
    if op.is_mutation() != call.right.writes() {
        return Err(denied());
    }
    Ok(op)
}
impl Shared {
    pub(in crate::runtime) async fn answer_knowledge(&self, peer: i64, call: Call) -> Outcome {
        let Ok(_slot) = self.comb_slots.clone().try_acquire_owned() else {
            return Outcome::Busy;
        };
        let writes = call.right.writes();
        let mut phase = "admission";
        let failure = if writes {
            Outcome::Uncertain
        } else {
            Outcome::Unavailable
        };
        match tokio::time::timeout(
            Duration::from_secs(11),
            self.service_knowledge(peer, call, &mut phase),
        )
        .await
        {
            Ok(Ok(v)) => v,
            Ok(Err(e))
                if matches!(e.code(), "invalid_request" | "binding_conflict")
                    && phase == "admission" =>
            {
                Outcome::Forbidden
            }
            Ok(Err(e)) => {
                tracing::warn!(name:"federation.comb_failed",peer_slot=peer,phase=phase,
                    code=e.code(),error=&e as &(dyn std::error::Error+'static),
                    decision=if writes {"uncertain"} else {"unavailable"});
                failure
            }
            Err(e) => {
                tracing::warn!(name:"federation.comb_timeout",peer_slot=peer,phase=phase,
                    error=&e as &(dyn std::error::Error+'static),decision="stop_wait");
                failure
            }
        }
    }
    async fn service_knowledge(
        &self,
        peer: i64,
        call: Call,
        phase: &mut &'static str,
    ) -> Result<Outcome> {
        let op = parse(&call)?;
        let _operation = match &call.operation {
            Some(id) => Some(self.comb_operations.lock(id).await),
            None => None,
        };
        let request = call.clone();
        let admission = self
            .with(move |core| {
                core.atomic(|core| {
                    Scope::read(core.store().distributed())?.admit_knowledge(peer, &request)
                })
            })
            .await?;
        if let Some(v) = admission.prior {
            return Ok(v);
        }
        *phase = "service";
        let mut outcome = invoke(
            peer,
            &call,
            &op,
            admission.earlier_uncertainty,
            (admission.binding, admission.record),
        )
        .await?;
        if !call.right.writes() {
            return projection::read(self, peer, &call, outcome).await;
        }
        if let Some(id) = call.operation {
            // A previous submission without a durable rejection could have
            // succeeded. Only the service receipt may resolve that ambiguity.
            if admission.earlier_uncertainty
                && !matches!(outcome, Outcome::Success { .. } | Outcome::Removed)
            {
                outcome = Outcome::Uncertain;
            }
            if admission.attempt != 0 && !matches!(outcome, Outcome::Uncertain) {
                *phase = "settlement";
                let record = if matches!(outcome, Outcome::Success { .. }) {
                    encode(&Outcome::Success { value: Value::Null })?
                } else {
                    encode(&outcome)?
                };
                let settled = self.with(move|core|{
                    core.store().distributed().execute("UPDATE dh_knowledge_writes SET decision=?3,request=NULL WHERE operation=?1 AND attempts=?2",
                        params![id.to_string(),admission.attempt,record]).runtime()
                }).await?;
                if settled != 1 {
                    let known = matches!(outcome, Outcome::Success { .. } | Outcome::Removed);
                    tracing::warn!(name:"federation.comb_settlement_missed",peer_slot=peer,
                        phase="settlement",count=settled,decision=if known {"keep_receipt"} else {"uncertain"});
                    if !known {
                        return Ok(Outcome::Uncertain);
                    }
                }
            }
        }
        Ok(outcome)
    }
}

async fn invoke(
    peer: i64,
    call: &Call,
    op: &comb_protocol::service::Operation,
    previous_uncertainty: bool,
    (binding, path): (Binding, PathBuf),
) -> Result<Outcome> {
    let connection = tokio::task::spawn_blocking(move || {
        if Binding::read(&path)? != binding {
            return Err(comb_protocol::Error::forbidden());
        }
        binding.connection().map(|b| (b, binding, path))
    })
    .await
    .map_err(|e| invalid().with_source(e))?;
    Ok(match connection {
        Err(error) => {
            tracing::warn!(name:"federation.comb_binding_failed",peer_slot=peer,code=error.code.as_str(),error=&error as &(dyn std::error::Error+'static),decision="reject_call");
            Outcome::Unavailable
        }
        Ok((connection, binding, path)) => {
            let claim = LocalClaim::Agent {
                id: call.claim.agent.to_string(),
                role: call.claim.role.clone(),
                execution: call.claim.execution.to_string(),
                turn: call.claim.turn.to_string(),
            };
            let sent = AtomicBool::new(false);
            let stage = AtomicU8::new(0);
            let result = client::call_checked(
                &connection,
                op,
                claim,
                Duration::from_secs(8),
                (
                    |stream| {
                        stage.store(1, Ordering::Release);
                        let socket = std::os::unix::net::UnixStream::from(
                            stream.as_fd().try_clone_to_owned()?,
                        );
                        let pid = crate::os::peer_pid(&socket)?;
                        binding.check_peer(&path, pid)?;
                        stage.store(2, Ordering::Release);
                        Ok(())
                    },
                    || sent.store(true, Ordering::Release),
                ),
            )
            .await;
            match result {
                Ok(value) if !call.right.writes() => Outcome::Success { value },
                Ok(v) => projection::project(peer, call, &v),
                Err(e) if e.code == comb_protocol::ErrorCode::ResultRemoved => Outcome::Removed,
                Err(e) if e.file_committed || e.code == comb_protocol::ErrorCode::Uncertain => {
                    tracing::warn!(name:"federation.comb_reply_failed",peer_slot=peer,phase="service_reply",
                        code=e.code.as_str(),error=&e as &(dyn std::error::Error+'static),decision="uncertain");
                    Outcome::Uncertain
                }
                Err(e) if !sent.load(Ordering::Acquire) => {
                    let phase = match stage.load(Ordering::Acquire) {
                        0 => "connect",
                        1 => "identity",
                        _ => "encode",
                    };
                    tracing::warn!(name:"federation.comb_connection_failed",peer_slot=peer,phase=phase, code=e.code.as_str(),error=&e as &(dyn std::error::Error+'static),decision="reject_call");
                    Outcome::Unavailable
                }
                Err(e) if !call.right.writes() => read_refusal(peer, call.right, e),
                Err(e) if e.input().is_some() => Outcome::WriteError {
                    error: json!(mcp::tool_error(call.right.tool(), e)),
                },
                Err(e) => service_refusal(peer, &e, previous_uncertainty),
            }
        }
    })
}
fn read_refusal(peer: i64, right: Right, e: comb_protocol::Error) -> Outcome {
    // Client transport and decoding errors have a local source. Normal
    // request outcomes (including incomplete graphs) arrive over the wire.
    if std::error::Error::source(&e).is_some() || e.code == comb_protocol::ErrorCode::Forbidden {
        tracing::warn!(name:"federation.comb_reply_failed",peer_slot=peer,phase="service_reply",
            code=e.code.as_str(),error=&e as &(dyn std::error::Error+'static),decision="reject_result");
    }
    Outcome::ReadError {
        error: json!(mcp::tool_error(right.tool(), e)),
    }
}
fn service_refusal(peer: i64, e: &comb_protocol::Error, previous_uncertainty: bool) -> Outcome {
    use comb_protocol::ErrorCode as Code;
    let answer = match e.code {
        Code::ConsolidationConflict | Code::ConsolidationLimit | Code::ImmutableTimeline => {
            Outcome::WriteError { error: json!(e) }
        }
        Code::Forbidden
            if e.message == comb_protocol::Error::configured_reviewer_required().message =>
        {
            Outcome::ReviewerRequired
        }
        _ => refusal(e.code),
    };
    if previous_uncertainty || matches!(answer, Outcome::Unavailable | Outcome::Forbidden) {
        let decision = if previous_uncertainty {
            "retain_uncertainty"
        } else if matches!(answer, Outcome::Forbidden) {
            "forbidden"
        } else {
            "unavailable"
        };
        tracing::warn!(name:"federation.comb_reply_failed",peer_slot=peer,phase="service_reply",
                            code=e.code.as_str(),error=e as &(dyn std::error::Error+'static),decision=decision);
    }
    answer
}
fn refusal(code: comb_protocol::ErrorCode) -> Outcome {
    use comb_protocol::ErrorCode as Code;
    match code {
        Code::Conflict | Code::RequestConflict => Outcome::Conflict,
        Code::NotFound => Outcome::Missing,
        Code::CombBusy | Code::EmbeddingsBusy => Outcome::Busy,
        Code::Forbidden => Outcome::Forbidden,
        Code::Input(_)
        | Code::InvalidArguments
        | Code::InvalidRequest
        | Code::InvalidRequestId
        | Code::InvalidLimit
        | Code::InvalidPage
        | Code::InvalidCapture
        | Code::InvalidEvidence
        | Code::InvalidSearch
        | Code::InvalidSlug
        | Code::InvalidTimeline
        | Code::InvalidFrontmatter
        | Code::PageLimit
        | Code::ChunkLimit
        | Code::SizeLimit
        | Code::EmbeddingInputTooLarge
        | Code::EmbeddingInputRejected => Outcome::Invalid,
        _ => Outcome::Unavailable,
    }
}

#[cfg(test)]
#[tokio::test]
async fn duplicate_knowledge_writes_wait_for_owner_settlement() {
    let gates = CombOperations::default();
    let id: Id = format!("dh1.{}.1.o.1", "a".repeat(32)).parse().unwrap();
    let mut other = id.clone();
    other.serial = 2;
    let first = gates.lock(&id).await;
    let second = gates.lock(&id);
    tokio::pin!(second);
    tokio::select! { biased;
        _=&mut second=>panic!("overlapping admission"),
        _=gates.lock(&other)=>{}
    }
    drop(first);
    let _second = tokio::time::timeout(Duration::from_secs(1), second)
        .await
        .unwrap();
    assert_eq!(gates.0.lock().await.len(), 2);
}
