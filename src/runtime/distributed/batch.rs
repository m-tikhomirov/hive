//! The origin accepts local work, letters and reservations in one transaction.
//! Only the particular submission that committed a reservation may start it.
//! Replays just overlay the latest decisions on the original ordered response.
use super::*;
use crate::{
    error::Error,
    federation::{mail::Transfer, operations::Intent},
    runtime::{
        Core,
        api::{
            self, Input,
            batch::{at_index, error},
        },
        domain::DeliveryMode,
        preflight::request::Facts,
        store::MemberInput,
    },
};
use collection::BatchSlot;
use hive_input::Code;
use std::{collections::HashSet, sync::Arc};
mod accept;
mod live;

type Parcel = (String, Vec<Transfer>);

#[derive(Debug)]
enum Destination {
    Local,
    Letter(Id, Option<Parcel>),
    Live(Vec<Transfer>),
    Refused(Box<Error>),
}
#[derive(Debug)]
pub(in crate::runtime) struct MeshBatch {
    attempt: String,
    independent: bool,
    destinations: Vec<Destination>,
}
impl MeshBatch {
    pub(in crate::runtime) fn independent(&self) -> bool {
        self.independent
    }
    pub(in crate::runtime) fn remote(&self, index: usize) -> bool {
        !matches!(self.destinations.get(index), Some(Destination::Local))
    }
}
fn conflict() -> Error {
    Error::request_conflict("A new joined batch requires fresh, distinct operation request IDs.")
}
fn indexed(index: usize) -> Result<i64> {
    i64::try_from(index).map_err(|e| invalid().with_source(e))
}
fn index(value: i64) -> Result<usize> {
    usize::try_from(value).map_err(|e| invalid().with_source(e))
}

fn independent(args: &api::BatchArgs) -> Result<bool> {
    match &args.per_operation {
        Input::Missing => Ok(false),
        Input::Valid(b) => Ok(*b),
        Input::Invalid(_) => Err(error(Code::InvalidValue, "/per_operation", "a boolean")),
    }
}
impl Scope<'_> {
    fn destination(
        &self,
        item: &api::BatchItem,
        raw: &mut Value,
        caller: &Caller,
    ) -> Result<Destination> {
        if !item.remote_candidate(Some(self.slot)) {
            self.input(raw, caller.agent_id().is_some())?;
            return Ok(Destination::Local);
        }
        let op = item.operation()?;
        match op.request.request {
            Request::Send(a) => {
                let id = self.requested(
                    a.target.required(Op::Send, "/target")?,
                    Kind::Agent,
                    "/target",
                )?;
                if id.issuer == self.slot {
                    return Err(denied());
                }
                if matches!(a.delivery_mode()?, None | Some(DeliveryMode::NextTurn)) {
                    Ok(Destination::Letter(id, None))
                } else {
                    Ok(Destination::Live(vec![]))
                }
            }
            Request::Spawn(_) | Request::Terminate(_) => Ok(Destination::Live(vec![])),
            _ => Err(denied()),
        }
    }
    fn prepare_batch(&self, caller: &Caller, mut env: RequestEnvelope) -> Result<RequestEnvelope> {
        let Request::Batch(args) = &env.request else {
            return Err(invalid());
        };
        let mut plan = MeshBatch {
            attempt: uuid::Uuid::new_v4().to_string(),
            independent: independent(args)?,
            destinations: vec![],
        };
        let mut raw = env.clone().into_raw();
        if args.close_join.is_missing() {
            for (i, item) in env.checked_batch_items()?.iter().enumerate() {
                let op = item.operation().map_err(|e| at_index(e, i))?;
                if !args.join.is_missing()
                    && matches!(&op.request.request,Request::Send(a) if !matches!(a.delivery_mode()?,None|Some(DeliveryMode::NextTurn)))
                {
                    return Err(at_index(
                        error(
                            Code::ConflictingArguments,
                            "/mode",
                            "join sends require next-turn delivery to another agent",
                        ),
                        i,
                    ));
                }
                let destination = match self.destination(item, &mut raw["operations"][i], caller) {
                    Ok(Destination::Live(_)) if !plan.independent => {
                        return Err(at_index(
                            error(
                                Code::ConflictingArguments,
                                "/op",
                                "per_operation:true for live remote operations",
                            ),
                            i,
                        ));
                    }
                    Ok(d) => d,
                    Err(e) if plan.independent => refused(e),
                    Err(e) => return Err(at_index(e, i)),
                };
                plan.destinations.push(destination);
            }
        } else {
            if !args.operations.is_missing()
                || !args.per_operation.is_missing()
                || !args.join.is_missing()
            {
                return Err(error(
                    Code::ConflictingArguments,
                    "/close_join",
                    "close_join alone instead of operations",
                ));
            }
            let Some(key) = args.close_join.as_str() else {
                return Err(error(Code::InvalidValue, "/close_join", "a join ID"));
            };
            raw["close_join"] = json!(self.selected_local(key, "j", "/close_join")?);
        }
        // Keep the original external bytes as the durable fingerprint.
        env.request = RequestEnvelope::new(raw).request;
        env.mesh_batch = Some(Arc::new(plan));
        Ok(env)
    }
}
impl Shared {
    pub(super) async fn route_batch(
        &self,
        caller: Caller,
        id: String,
        args: RequestEnvelope,
    ) -> Result<Value> {
        if caller.is_system() {
            return Err(denied());
        }
        let prepared = self
            .with({
                let caller = caller.clone();
                let id = id.clone();
                move |core| {
                    caller.check(core)?;
                    if let Some(agent) = caller.agent_id()
                        && core.store().agent_catalog(agent)?.number() < 3
                    {
                        return Err(denied());
                    }
                    let scope = Scope::read(core.store().distributed())?;
                    if let Some(prior) = core.replay(&caller, &id, &args)? {
                        return Ok(Err(scope.decisions(
                            caller.name(),
                            &id,
                            prior.into_value(),
                        )?));
                    }
                    Ok(Ok(scope.prepare_batch(&caller, args)?))
                }
            })
            .await?;
        let mut request = match prepared {
            Ok(v) => v,
            Err(old) => return Ok(old),
        };
        self.capture_peers(&caller, &mut request).await?;
        let plan = request.mesh_batch.as_ref().ok_or_else(invalid)?.clone();
        let hub = self.clone();
        // The response socket does not own the handoff between commit and dispatch.
        tokio::spawn(async move {
            let value = hub
                .dispatch_local(caller.clone(), id.clone(), request.clone())
                .await?
                .into_value();
            if plan.independent {
                hub.issue_reserved(&caller, &id, &plan.attempt, &request)
                    .await?;
            }
            hub.with(move |core| {
                Scope::read(core.store().distributed())?.decisions(caller.name(), &id, value)
            })
            .await
        })
        .await
        .map_err(|e| invalid().with_source(e))?
    }
    async fn capture_peers(&self, caller: &Caller, env: &mut RequestEnvelope) -> Result<()> {
        let mut plan = env.mesh_batch.take().ok_or_else(invalid)?;
        let inner = Arc::get_mut(&mut plan).ok_or_else(invalid)?;
        for (i, dest) in inner.destinations.iter_mut().enumerate() {
            if !matches!(dest, Destination::Letter(..) | Destination::Live(_)) {
                continue;
            }
            let op = env.checked_batch_items()?[i].operation_for(env)?;
            match self.snapshot_change(caller, &op.request.request).await {
                Ok(Some((root, files))) => match dest {
                    Destination::Letter(_, parcel) => *parcel = Some((root, files)),
                    Destination::Live(data) => *data = files,
                    _ => return Err(invalid()),
                },
                Ok(None) => {}
                Err(e) if inner.independent => *dest = refused(e),
                Err(e) => return Err(at_index(e, i)),
            }
        }
        env.mesh_batch = Some(plan);
        Ok(())
    }
}

fn infrastructure(e: &Error) -> bool {
    matches!(e.code(), "database_error" | "internal_error" | "state_io")
        || (e.code() == "invalid_request"
            && std::error::Error::source(e).is_some()
            && !e.is_input_path_error())
}
fn refused(e: Error) -> Destination {
    if infrastructure(&e) {
        tracing::warn!(name:"federation.batch_prepare_failed",code=e.code(),error=&e as &(dyn std::error::Error+'static),decision="reject_item");
    }
    Destination::Refused(Box::new(e))
}
