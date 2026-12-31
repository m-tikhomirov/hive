//! Discovery across independent indexes. Never merge scores or graph edges.
use super::{
    Bridge, Call, Caller, Id, MAX_REQUEST, Right, Scope, Shared, Value, active, comb, json, mcp,
    provenance, request_fits,
};
use comb_protocol::service::Operation;
use tokio::{
    task::JoinSet,
    time::{Duration, Instant, timeout_at},
};

const PARALLEL: usize = 4;
const BUDGET: Duration = Duration::from_secs(22);
const TOOL_BYTES: usize = 8 * 1024 * 1024;
const SEARCH: &str = "comb_search";
struct Root {
    name: String,
    id: Option<Id>,
    slot: i64,
    local: bool,
}

type Local = comb::Result<(Bridge, tokio::sync::OwnedSemaphorePermit)>;

impl Shared {
    pub(super) async fn search_all(&self, caller: Caller, mut args: Value) -> comb::Result<Value> {
        let deadline = Instant::now() + BUDGET;
        args.as_object_mut()
            .ok_or_else(|| comb::Error::new("invalid_request", "Expected search arguments."))?
            .remove("comb_id");
        if args.get("graph").is_some() {
            return Err(comb::Error::new(
                "invalid_request",
                "Choose one comb_id to include a graph report.",
            ));
        }
        let op = mcp::operation(SEARCH, args.clone(), None)?;
        if crate::runtime::api::encoded_len(&args) > MAX_REQUEST {
            return Err(comb::Error::new(
                "invalid_request",
                "Shorten the search to fit the 1 MiB request limit.",
            ));
        }
        let (roots, mut local) =
            timeout_at(deadline, self.roots(&caller))
                .await
                .map_err(|e| {
                    crate::observability::observation_failed("comb_discovery", &e);
                    comb::Error::new("comb_unavailable", "Comb discovery timed out.")
                })??;
        let mut groups:Vec<_>=roots.iter().map(|r|json!({
           "name":r.name,"comb_id":r.id,"node_slot":r.slot,"local":r.local,
           "error":comb::Error::new("comb_unavailable","Search deadline reached. Retry this Comb by ID.")
        })).collect();
        // Reserve a complete error per unfinished group before adding hits.
        let mut left = TOOL_BYTES.saturating_sub(crate::runtime::api::encoded_len(&groups) + 128);
        let mut tasks = JoinSet::new();
        let mut iter = roots.into_iter().enumerate();
        loop {
            while tasks.len() < PARALLEL && Instant::now() < deadline {
                let Some((index, root)) = iter.next() else {
                    break;
                };
                let hub = self.clone();
                let (caller, args) = (caller.clone(), args.clone());
                // Every export, including our own, must verify the registered service.
                let conn = if root.id.is_none() {
                    local.take()
                } else {
                    None
                };
                tasks.spawn(async move {
                    let result = hub.search_root(caller, root.id, args, conn).await;
                    (index, result)
                });
            }
            if tasks.is_empty() {
                break;
            }
            match timeout_at(deadline, tasks.join_next()).await {
                Ok(Some(Ok((index, result)))) => {
                    fill(&mut groups[index], result, &mut left);
                }
                Ok(Some(Err(e))) => {
                    crate::observability::observation_failed("comb_search_worker", &e);
                    return Err(comb::Error::new(
                        "worker_failed",
                        "A search worker stopped unexpectedly.",
                    ));
                }
                Ok(None) => break,
                Err(e) => {
                    crate::observability::observation_failed("comb_search_deadline", &e);
                    break;
                }
            }
        }
        drop(tasks);
        let complete = groups.iter().all(|g| g.get("result").is_some());
        comb::bounded_reply(Ok(json!({"groups":groups,"complete":complete})), &op)
    }

    async fn roots(&self, caller: &Caller) -> comb::Result<(Vec<Root>, Option<Local>)> {
        let owner = caller.clone();
        let (slot, inventory) = self
            .with(move |core| {
                active(core, &owner)?;
                let db = core.store().distributed();
                let slot = Scope::read(db)?.slot;
                Ok((slot, crate::federation::directory::discovered(db)?))
            })
            .await
            .map_err(comb::runtime_error)?;
        let attest = self.comb_attestation(caller.clone()).await?;
        let local = if attest.binding.is_some() {
            Some(match self.comb_slots.clone().try_acquire_owned() {
                Ok(permit) => comb::load_connection(&attest, SEARCH, permit).await,
                Err(e) => {
                    crate::observability::observation_failed("comb_local_capacity", &e);
                    Err(comb::Error::new(
                        "comb_busy",
                        "Local search capacity is occupied.",
                    ))
                }
            })
        } else {
            None
        };
        let binding = local
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .map(|(c, _)| c.credential.comb_id.as_str());
        let mut roots = vec![];
        let mut matched = false;
        for (peer, info) in inventory {
            for store in info.combs {
                let same = peer == slot && binding == Some(store.binding.as_str());
                matched |= same;
                roots.push(Root {
                    name: store.name,
                    id: Some(store.id),
                    slot: peer,
                    local: peer == slot,
                });
            }
        }
        if local.is_some() && !matched {
            roots.push(Root {
                name: "local".into(),
                id: None,
                slot,
                local: true,
            });
        }
        Ok((roots, if matched { None } else { local }))
    }

    async fn search_root(
        &self,
        caller: Caller,
        id: Option<Id>,
        arguments: Value,
        local: Option<Local>,
    ) -> comb::Result<Value> {
        if let Some(local) = local {
            let (connection, _permit) = local?;
            let claim = self.comb_attestation(caller).await?.claim;
            let op: Operation = mcp::operation(SEARCH, arguments, None)?;
            return comb::submit(SEARCH, &connection, &op, claim, || {}).await;
        }
        let comb_id =
            id.ok_or_else(|| comb::Error::new("invalid_request", "Expected an export ID."))?;
        let claim = self
            .with(move |core| {
                let agent = active(core, &caller)?;
                provenance(&Scope::read(core.store().distributed())?, &agent)
            })
            .await
            .map_err(comb::runtime_error)?;
        let call = Call {
            comb_id,
            arguments,
            operation: None,
            right: Right::Search,
            claim,
        };
        if !request_fits(&call) {
            return Err(comb::Error::new(
                "invalid_request",
                "Shorten the search to fit the 1 MiB request limit.",
            ));
        }
        let mut reply = self.submit_remote(call, true, None).await?;
        Ok(reply["result"].take())
    }
}

fn fill(group: &mut Value, result: comb::Result<Value>, left: &mut usize) {
    let (key, value) = match result {
        Ok(value) => ("result", value),
        Err(error) => ("error", json!(error)),
    };
    let available = *left + crate::runtime::api::encoded_len(&group["error"]);
    let size = crate::runtime::api::encoded_len(&value) + usize::from(key == "result");
    if size <= available {
        *left = available - size;
        if let Some(obj) = group.as_object_mut() {
            obj.remove("error");
        }
        group[key] = value;
    } else {
        group["error"] = json!(comb::Error::new(
            "result_too_large",
            "Use one Comb or reduce limit."
        ));
    }
}
