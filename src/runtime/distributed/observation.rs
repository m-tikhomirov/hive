//! External observation is an authenticated, bounded read. It never queues
//! input on a peer, and losing the link cannot cancel a durable delivery.
use super::*;
use crate::{
    error::Error,
    federation::mail::{Answer, Artifact, Content, Lookup, Observation},
    runtime::{
        api::{
            CallOutcome,
            pagination::{bytes, number, rows},
        },
        store::Queries,
    },
};
use std::collections::HashMap;
use tokio::sync::{Mutex, mpsc, oneshot};

pub(crate) type Probe = (Lookup, oneshot::Sender<Answer>, oneshot::Sender<()>);
pub(in crate::runtime) type Routes = Mutex<HashMap<i64, mpsc::Sender<Probe>>>;
enum Action {
    Local,
    Send(Id),
    History(Value),
    Wait(Observation),
    Range(Id, u64, u64),
}
impl Shared {
    pub(super) fn peer_reader(&self) -> Result<Reader> {
        self.reader.get().ok_or_else(denied)?.upgrade()
    }
    pub(crate) async fn register_link(&self, peer: i64) -> mpsc::Receiver<Probe> {
        let (send, receive) = mpsc::channel(16);
        self.routes.lock().await.insert(peer, send);
        receive
    }
    pub(super) async fn probe(&self, peer: i64, lookup: Lookup) -> Option<Answer> {
        self.dispatch_probe(peer, lookup).await.ok().flatten()
    }
    // Err means the transport never took ownership. Once taken, a missing
    // answer cannot prove the peer didn't receive and commit the request.
    pub(super) async fn dispatch_probe(
        &self,
        peer: i64,
        lookup: Lookup,
    ) -> std::result::Result<Option<Answer>, ()> {
        let deadline = if matches!(lookup, Lookup::Operation { .. } | Lookup::Knowledge { .. }) {
            14
        } else {
            3
        };
        let (send, response) = oneshot::channel();
        let (start, mut started) = oneshot::channel();
        self.routes
            .lock()
            .await
            .get(&peer)
            .ok_or(())?
            .try_send((lookup, send, start))
            .map_err(|_| ())?;
        let answer = tokio::time::timeout(std::time::Duration::from_secs(deadline), response)
            .await
            .ok()
            .and_then(std::result::Result::ok);
        // Race timeout against the transport's send. close prevents a
        // previously queued request from being issued after this decision.
        started.close();
        started.try_recv().map_err(|_| ())?;
        Ok(answer)
    }
    pub(crate) async fn answer(&self, peer: i64, lookup: Lookup) -> Result<Answer> {
        if let Lookup::Knowledge { call } = lookup {
            #[cfg(feature = "comb")]
            return Ok(Answer::Knowledge(self.answer_knowledge(peer, *call).await));
            #[cfg(not(feature = "comb"))]
            {
                let _ = call;
                return Ok(Answer::Knowledge(
                    crate::federation::knowledge::Outcome::Unavailable,
                ));
            }
        }
        if let Lookup::Operation { operation } = lookup {
            return self.answer_operation(peer, *operation).await;
        }
        self.peer_reader()?
            .directory(move |q| {
                let scope = Scope::read(q.distributed())?;
                // A lookup failure belongs to this probe. Never abort a
                // concurrent receipt exchange because one range is invalid.
                Ok(match scope.observe(q, peer, lookup) {
                    Ok(reply) => reply,
                    Err(e) => match e.code() {
                        "result_expired" => Answer::Expired,
                        "artifact_unavailable" => Answer::ArtifactUnavailable,
                        "invalid_artifact_offset" => Answer::InvalidOffset,
                        "invalid_request" | "unsupported_operation" => Answer::Denied,
                        _ => {
                            tracing::warn!(name:"federation.lookup_failed",peer_slot=peer,
                                phase="owner_lookup",code=e.code(),
                                error=&e as &(dyn std::error::Error+'static),decision="unavailable");
                            Answer::Unavailable
                        }
                    },
                })
            })
            .await
    }
    async fn owner_result(&self, mut view: Observation) -> Result<Observation> {
        if view.delivery_state == "accepted" && view.outcome == CallOutcome::Pending {
            let peer = view.recipient.issuer;
            match self
                .probe(
                    peer,
                    Lookup::Result {
                        id: view.message_id.clone(),
                    },
                )
                .await
            {
                Some(Answer::Result(found))
                    if view.message_id == found.message_id && view.recipient == found.recipient =>
                {
                    if let Some(id) = &found.turn_id
                        && (id.issuer != peer
                            || id.kind != Kind::Turn
                            || id.federation != view.recipient.federation)
                    {
                        return Err(denied());
                    }
                    if let Some(Content::Artifact { artifact }) = &found.output
                        && (artifact.id.issuer != peer
                            || artifact.id.kind != Kind::Artifact
                            || artifact.id.federation != view.recipient.federation)
                    {
                        return Err(denied());
                    }
                    validate_status(&found)?;
                    view = found;
                }
                Some(Answer::Expired) => return Err(expired()),
                Some(Answer::Unavailable) => {
                    view.outcome = CallOutcome::ObservationUnavailable;
                }
                Some(_) => return Err(denied()),
                None => {}
            }
        }
        Ok(view)
    }
    pub(super) async fn route_mail(
        &self,
        caller: &Caller,
        request_id: &str,
        request: &RequestEnvelope,
    ) -> Result<Option<Route>> {
        let actor = caller.clone();
        let args = request.request.clone();
        let action = self
            .peer_reader()?
            .directory(move |q| {
                if let Some(owner) = actor.agent_id() {
                    actor.check_read(q)?;
                    if q.agent_catalog(owner)?.number() < 3 {
                        return Ok(Action::Local);
                    }
                }
                let scope = Scope::read(q.distributed())?;
                scope.action(&actor, &args)
            })
            .await?;
        let reply = match action {
            Action::Local => return Ok(None),
            Action::History(value) => value,
            Action::Send(to) => {
                return self
                    .queue_letter(caller.clone(), request_id.into(), request.clone(), to)
                    .await
                    .map(Some);
            }
            Action::Wait(view) => json!(self.owner_result(view).await?),
            Action::Range(id, offset, limit) => {
                match self
                    .probe(
                        id.issuer,
                        Lookup::Output {
                            id: id.clone(),
                            offset,
                            limit,
                        },
                    )
                    .await
                {
                    Some(Answer::Output(output)) => {
                        let value = json!(output);
                        operations::check_output(&id, offset, limit, &value)?;
                        value
                    }
                    Some(Answer::Expired) => return Err(expired()),
                    Some(Answer::Denied) if self.operator_only => {
                        let op = crate::federation::operations::Operation::Output {
                            id: id.clone(),
                            offset,
                            limit,
                        };
                        let crate::federation::operations::Reply::View { value } =
                            self.rpc(id.issuer, op).await?
                        else {
                            return Err(denied());
                        };
                        value
                    }
                    Some(Answer::InvalidOffset) => {
                        return Err(Error::invalid_artifact_offset(
                            "Offset must start at a UTF-8 boundary.",
                        ));
                    }
                    Some(Answer::ArtifactUnavailable) => {
                        return Err(Error::artifact_unavailable(
                            "Artifact length or requested offset is invalid.",
                        ));
                    }
                    Some(Answer::Unavailable) | None => {
                        return Err(Error::artifact_unavailable(
                            "Remote output is unavailable. Retry when the peer is online.",
                        ));
                    }
                    _ => return Err(denied()),
                }
            }
        };
        Ok(Some(Route::Reply(reply)))
    }
}
fn validate_status(view: &Observation) -> Result<()> {
    let state =
        crate::runtime::domain::MessageState::parse(&view.delivery_state).ok_or_else(denied)?;
    let expected = crate::runtime::store::call_outcome(state);
    let held = expected == CallOutcome::Pending && view.outcome == CallOutcome::Held;
    if (!held && view.outcome != expected)
        || view
            .delivery_error
            .as_deref()
            .is_some_and(|code| code != state.as_str())
        || (expected == CallOutcome::Pending && view.output.is_some())
    {
        return Err(denied());
    }
    Ok(())
}
fn expired() -> Error {
    Error::result_expired("Compaction expired this message's retained output.")
}
impl Scope<'_> {
    fn require_issuer(&self, id: &Id, field: &str, history: bool) -> Result<()> {
        if self.member(id.issuer)? {
            return Ok(());
        }
        let issued = self
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM dh_streams WHERE peer=?1)",
                [id.issuer],
                |row| row.get::<_, bool>(0),
            )
            .runtime()?;
        if history && issued {
            return Ok(());
        }
        Err(Op::Control.error(
            hive_input::Code::InvalidValue,
            field,
            if history {
                "an agent ID from a current or former member of this federation"
            } else {
                "an artifact ID from an active member of this federation"
            },
        ))
    }
    fn action(&self, caller: &Caller, request: &Request) -> Result<Action> {
        let value = match request {
            Request::Send(a) => a.target.as_str(),
            Request::Messages(a) => a.target.as_str(),
            Request::MessageResult(a) => a.message_id.as_str(),
            Request::Output(a) => a.id.as_str(),
            _ => None,
        };
        let Some(value) = value.filter(|s| s.starts_with("dh1.")) else {
            return Ok(Action::Local);
        };
        let (kind, field) = match request {
            Request::MessageResult(_) => (Kind::Message, "/message_id"),
            Request::Output(_) => (Kind::Artifact, "/id"),
            _ => (Kind::Agent, "/target"),
        };
        let id = self.requested(value, kind, field)?;
        if id.issuer == self.slot {
            if matches!(request, Request::MessageResult(_))
                && id.kind == Kind::Message
                && caller.is_human()
            {
                return self.wait(id);
            }
            return Ok(Action::Local);
        }
        match request {
            Request::Send(_) if id.kind == Kind::Agent => Ok(Action::Send(id)),
            Request::Messages(a) if id.kind == Kind::Agent => {
                self.require_issuer(&id, field, true)?;
                let before = crate::runtime::api::pagination::before(&a.before)
                    .map_err(|e| e.for_request(request))?
                    .unwrap_or(i64::MAX as u64);
                let limit = number(&a.limit, 100, "/limit")
                    .and_then(rows)
                    .map_err(|e| e.for_request(request))?;
                self.history(
                    caller.name(),
                    &id,
                    i64::try_from(before).map_err(|e| {
                        Op::Messages
                            .error(
                                hive_input::Code::OutOfRange,
                                "/before",
                                "a message cursor no larger than 9223372036854775807",
                            )
                            .with_source(e)
                    })?,
                    limit,
                )
                .map(Action::History)
            }
            Request::Output(a) if id.kind == Kind::Artifact && caller.is_human() => {
                self.require_issuer(&id, field, false)?;
                Ok(Action::Range(
                    id,
                    number(&a.offset, 0, "/offset").map_err(|e| e.for_request(request))?,
                    number(&a.limit, 65536, "/limit")
                        .and_then(bytes)
                        .map_err(|e| e.for_request(request))?,
                ))
            }
            _ => Err(denied()),
        }
    }
    fn history(&self, sender: &str, target: &Id, before: i64, limit: u64) -> Result<Value> {
        let mut sql=self.db.prepare_cached("SELECT o.seq,b.serial,o.state,o.outcome FROM dh_outbox o JOIN dh_ids b ON b.local=o.message AND b.kind='m'
               WHERE o.sender=?1 AND o.peer=?2 AND o.recipient=?3 AND o.seq<?4 ORDER BY o.seq DESC LIMIT ?5").runtime()?;
        let rows = sql
            .query_map(
                params![
                    sender,
                    target.issuer,
                    target.serial,
                    before,
                    crate::convert::capped_i64(limit + 1)
                ],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                },
            )
            .runtime()?;
        let mut messages = vec![];
        let mut next = None;
        let sender = self.qualified(sender, "a")?;
        for row in rows {
            let (seq, serial, state, outcome) = row.runtime()?;
            if u64::try_from(messages.len()).map_err(|e| invalid().with_source(e))? == limit {
                next = messages.last().and_then(|v: &Value| v["sequence"].as_i64());
                break;
            }
            messages.push(json!({"sequence":seq,"id":self.id(self.slot,Kind::Message,serial),"sender":sender,"recipient":target,"state":state,"outcome":outcome}));
        }
        Ok(json!({"messages":messages,"next_before":next}))
    }
    fn wait(&self, id: Id) -> Result<Action> {
        let Some((peer,serial,state,retired))=self.db.query_row("SELECT o.peer,o.recipient,o.state,s.retired FROM dh_outbox o JOIN dh_streams s ON s.peer=o.peer JOIN dh_ids b ON o.message=b.local
            WHERE b.kind='m' AND b.issuer=?1 AND b.serial=?2 AND o.sender='human'",params![id.issuer,id.serial],|r|
            Ok((r.get(0)?,r.get(1)?,r.get::<_,String>(2)?,r.get::<_,bool>(3)?))).optional().runtime()? else{return Ok(Action::Local)};
        let outcome = match state.as_str() {
            "accepted" if retired => CallOutcome::ObservationUnavailable,
            "queued_remote" | "accepted" => CallOutcome::Pending,
            "uncertain" => CallOutcome::Uncertain,
            "undeliverable" | "rejected" => CallOutcome::Cancelled,
            _ => return Err(invalid()),
        };
        Ok(Action::Wait(Observation {
            message_id: id,
            recipient: self.id(peer, Kind::Agent, serial),
            outcome,
            turn_id: None,
            output: None,
            delivery_error: (outcome != CallOutcome::Pending).then(|| {
                if retired && state == "accepted" {
                    "observation_unavailable".to_owned()
                } else {
                    state.clone()
                }
            }),
            delivery_state: state,
        }))
    }
    fn observe(&self, q: &Queries, peer: i64, lookup: Lookup) -> Result<Answer> {
        let id = match &lookup {
            Lookup::Operation { .. } | Lookup::Knowledge { .. } => return Err(denied()),
            Lookup::Result { id } => {
                self.verify(id, peer, Kind::Message)?;
                id
            }
            Lookup::Output { id, .. } => {
                self.verify(id, self.slot, Kind::Artifact)?;
                id
            }
        };
        let Some((local,message,serial))=self.db.query_row(
            "SELECT b.local,i.message,i.serial FROM dh_ids b
                JOIN dh_inbound i ON i.message=CASE WHEN b.kind='m' THEN b.local ELSE (SELECT message FROM dh_ranges WHERE artifact=b.local) END
                JOIN dh_exports e ON e.agent=i.recipient AND e.audience=i.peer
                WHERE b.issuer=?1 AND b.serial=?2 AND b.kind=?3 AND i.peer=?4 AND i.external=1",
            params![id.issuer,id.serial,id.kind.code(),peer],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get(2)?))
        ).optional().runtime()? else{
            // Withdrawal removes read access, not the origin's admission
            // receipt. Only a failed range lookup can fall back to history.
            return Ok(match lookup {
                Lookup::Result{..}=>Answer::Unavailable,
                _=>Answer::Denied,
            })
        };
        let result = q.bound_result(&message, peer)?;
        let terminal = !matches!(result.outcome, CallOutcome::Pending | CallOutcome::Held);
        if let Lookup::Output { id, offset, limit } = lookup {
            if !terminal
                || result
                    .output
                    .as_ref()
                    .and_then(|v| v["artifact"]["id"].as_str())
                    != Some(local.as_str())
            {
                return Ok(Answer::Denied);
            }
            let mut output = q.output(
                &local,
                offset,
                usize::try_from(bytes(limit)?).map_err(|e| invalid().with_source(e))?,
            )?;
            output.artifact_id = id.to_string();
            return Ok(Answer::Output(output));
        }
        let turn_id = match (result.execution_id.as_deref(), result.turn_id.as_deref()) {
            (Some(e), Some(t)) => self.turn(e, t)?.map(|s| s.parse()).transpose()?,
            _ => None,
        };
        let output = match result.output.filter(|_| terminal) {
            None => None,
            Some(v) if v["text"].is_string() => Some(Content::Text {
                text: v["text"].as_str().ok_or_else(invalid)?.to_owned(),
            }),
            Some(v) => Some(Content::Artifact {
                artifact: Artifact {
                    id: self
                        .qualified(v["artifact"]["id"].as_str().ok_or_else(invalid)?, "f")?
                        .parse()?,
                    bytes: v["artifact"]["bytes"].as_u64().ok_or_else(invalid)?,
                },
            }),
        };
        Ok(Answer::Result(Observation {
            message_id: self.id(peer, Kind::Message, serial),
            recipient: self.qualified(&result.recipient, "a")?.parse()?,
            delivery_state: result.delivery_state.as_str().to_owned(),
            outcome: result.outcome,
            turn_id,
            output,
            delivery_error: result
                .delivery_error
                .map(|_| result.delivery_state.as_str().to_owned()),
        }))
    }
}

#[test]
fn only_owner_delivery_states_matching_the_outcome_are_displayable() {
    let mut view = Observation {
        message_id: "dh1.11112222333344445555666677778888.1.m.2"
            .parse()
            .unwrap(),
        recipient: "dh1.11112222333344445555666677778888.2.a.1"
            .parse()
            .unwrap(),
        delivery_state: "accepted".into(),
        outcome: CallOutcome::Pending,
        delivery_error: None,
        turn_id: None,
        output: None,
    };
    validate_status(&view).unwrap();
    view.outcome = CallOutcome::Held;
    validate_status(&view).unwrap();
    view.delivery_state = "accepted\n\x1b[1A".into();
    assert!(validate_status(&view).is_err());
    view.delivery_state = "failed".into();
    view.outcome = CallOutcome::Replied;
    assert!(validate_status(&view).is_err());
    view.delivery_state = "completed".into();
    validate_status(&view).unwrap();
    view.delivery_error = Some("raw\ntext".into());
    assert!(validate_status(&view).is_err());
}
