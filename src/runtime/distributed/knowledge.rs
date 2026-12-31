//! Live Comb discovery and the origin's durable key namespace.
use super::*;
use crate::{
    federation::{
        knowledge::{Access, Call, Claim, Outcome, Right},
        mail::{Answer, Lookup},
    },
    runtime::{Core, comb, domain::Agent},
};
use comb_protocol::service::{auth::Connection as Bridge, mcp};
use sha2::{Digest, Sha256};
mod owner;
pub(in crate::runtime) use owner::CombOperations;
mod projection;
mod search;

const MAX_REQUEST: usize = 1024 * 1024;
const MAX_REPLY: usize = 2 * 1024 * 1024;

fn request_fits(call: &Call) -> bool {
    crate::runtime::api::encoded_len(&(
        u64::MAX,
        Lookup::Knowledge {
            call: Box::new(call.clone()),
        },
    )) <= MAX_REQUEST
}

fn encode<T: serde::Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|e| invalid().with_source(e))
}
fn decode<T: serde::de::DeserializeOwned>(data: &str) -> Result<T> {
    serde_json::from_str(data).map_err(|e| invalid().with_source(e))
}
fn digest<T: serde::Serialize>(value: &T) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(encode(value)?)))
}
fn conflict() -> crate::error::Error {
    crate::error::Error::binding_conflict(
        "This Comb request ID is bound to another target or input.",
    )
}
fn active(core: &Core, caller: &Caller) -> Result<Agent> {
    let agent = caller.checked_agent(core.store())?;
    if !matches!(caller, Caller::Agent { turn: Some(_), .. })
        || agent.control.is_some()
        || agent.redirect_pending
        || agent.terminal()
        || agent.turn_id.is_none()
        || agent.mesh_comb_role.is_none()
        || agent.tool_catalog.number() < 3
    {
        return Err(denied());
    }
    Ok(agent)
}
fn effective(agent: &Agent, scope: &Scope<'_>) -> Result<Vec<Access>> {
    let role = agent.mesh_comb_role.as_ref().ok_or_else(denied)?;
    let mut roots = Vec::new();
    for (_, info) in crate::federation::directory::discovered(scope.db)? {
        for store in info.combs {
            roots.push(Access {
                name: store.name,
                comb_id: store.id,
                role: role.role.clone(),
                allow: Right::ALL
                    .iter()
                    .copied()
                    .filter(|r| !matches!(r, Right::Promote | Right::Decide))
                    .collect(),
                requires_reviewer: vec![Right::Promote, Right::Decide],
            });
        }
    }
    Ok(roots)
}
fn provenance(s: &Scope<'_>, a: &Agent) -> Result<Claim> {
    let execution = a.execution_id.as_deref().ok_or_else(denied)?;
    let turn = a.turn_id.as_deref().ok_or_else(denied)?;
    Ok(Claim {
        agent: s.qualified(&a.id, "a")?.parse()?,
        execution: s.qualified(execution, "e")?.parse()?,
        turn: s.turn(execution, turn)?.ok_or_else(denied)?.parse()?,
        role: a.mesh_comb_role.clone().ok_or_else(denied)?.role,
    })
}
struct LocalKey {
    agent: String,
    key: String,
    hash: String,
}
impl LocalKey {
    fn release(&self, db: &Connection) -> Result<()> {
        // Do not discard the digest if another attempt may have been sent.
        let changed=db.execute(
            "UPDATE dh_knowledge_keys SET digest=CASE WHEN attempts=1 THEN NULL ELSE digest END,
             attempts=attempts-1 WHERE agent=?1 AND request=?2 AND digest=?3 AND attempts>0 AND operation IS NULL",
            params![self.agent,self.key,self.hash]).runtime()?;
        if changed != 1 {
            return Err(invalid());
        }
        Ok(())
    }
}
fn release_remote(db: &Connection, operation: &str) -> Result<i64> {
    db.query_row(
        "UPDATE dh_knowledge_keys SET attempts=attempts-1 WHERE operation=?1 AND attempts>0 RETURNING attempts",
        [operation],|row|row.get(0)).runtime()
}
impl Shared {
    // A saturated worker cannot start more calls. Inspect the prior key
    // without admitting an operation or resubmitting anything.
    pub(in crate::runtime) async fn busy_knowledge(
        &self,
        agent: &str,
        name: &str,
        args: &Value,
    ) -> comb::Error {
        let busy = comb::Error::new(
            "comb_busy",
            "Agent is interrupting or already has eight pending Comb calls.",
        );
        if !self.enrolled
            || !Right::from_tool(name).is_some_and(Right::writes)
            || args.get("comb_id").is_none()
        {
            return busy;
        }
        let Some(key) = args["request_id"].as_str().map(str::to_owned) else {
            return busy;
        };
        let agent = agent.to_owned();
        let request = key.clone();
        // This runs inside the provider frame loop. A saturated reader
        // must not hold up interrupts, deadlines, or completed callbacks.
        let lookup = async {
            self.peer_reader()?.directory(move|q|{
                q.distributed().query_row("SELECT operation, attempts>0 FROM dh_knowledge_keys WHERE agent=?1 AND request=?2 AND operation IS NOT NULL",
                    params![agent,request],|row| Ok((row.get::<_,String>(0)?,row.get::<_,bool>(1)?))).optional().runtime()
            }).await
        };
        let prior = match tokio::time::timeout(std::time::Duration::from_millis(25), lookup).await {
            Ok(prior) => prior,
            Err(cause) => {
                tracing::warn!(name:"federation.comb_lookup_timeout",
                    error=&cause as &(dyn std::error::Error+'static),decision="retain_uncertainty");
                return uncertain(Some(key), None);
            }
        };
        match prior {
            Ok(Some((op, true))) => uncertain(Some(key), Some(op)),
            Ok(Some((op, false))) => busy.remote(Some(key), Some(op), false),
            Ok(None) => busy.remote(Some(key), None, false),
            Err(e) => {
                tracing::warn!(name:"federation.comb_lookup_failed",code=e.code(),
                    error=&e as &(dyn std::error::Error+'static),decision="retain_uncertainty");
                uncertain(Some(key), None)
            }
        }
    }
    pub(in crate::runtime) async fn require_local_key(
        &self,
        caller: &Caller,
        key: &str,
    ) -> Result<()> {
        let agent = caller.agent_id().ok_or_else(denied)?.to_owned();
        let key = key.to_owned();
        self.peer_reader()?.directory(move|q|{
            let remote=q.distributed().query_row("SELECT EXISTS(SELECT 1 FROM dh_knowledge_keys WHERE agent=?1 AND request=?2 AND operation IS NOT NULL)",params![agent,key],|r|r.get::<_,bool>(0)).runtime()?;
            if remote{Err(conflict())}else{Ok(())}
        }).await
    }
    pub(in crate::runtime) async fn reserve_local_knowledge(
        &self,
        caller: &Caller,
        key: &str,
        (name, args): (&str, Value),
        b: &Bridge,
    ) -> Result<crate::runtime::hub::Reservation> {
        let destination = digest(&(&b.socket, &b.credential.comb_id, &b.credential.id))?;
        let hash = digest(&(name, args))?;
        let key = key.to_owned();
        let caller = caller.clone();
        self.reserving(move|core|{
            let agent=active(core,&caller)?.id;
            let changed=core.store().distributed().execute(
                "INSERT INTO dh_knowledge_keys(agent,request,destination,digest,attempts) VALUES(?1,?2,?3,?4,1)
                ON CONFLICT(agent,request) DO UPDATE SET digest=excluded.digest, attempts=attempts+1
                WHERE operation IS NULL AND destination=excluded.destination AND (digest IS NULL OR digest=excluded.digest)",
                params![agent,key,destination,hash]).runtime()?;
            if changed!=1{return Err(conflict())}
            Ok(LocalKey{agent,key,hash})
        }, |core,key| key.release(core.store().distributed())).await
    }
    pub(in crate::runtime) async fn remote_knowledge(
        &self,
        caller: Caller,
        name: String,
        mut args: Value,
    ) -> comb::Result<Value> {
        if name == "hive_combs" {
            if !args.as_object().is_some_and(serde_json::Map::is_empty) {
                return Err(comb::Error::new(
                    "invalid_request",
                    "hive_combs takes no arguments.",
                ));
            }
            return self
                .with(move |core| {
                    let a = active(core, &caller)?;
                    let s = Scope::read(core.store().distributed())?;
                    Ok(json!({"combs":effective(&a,&s)?}))
                })
                .await
                .map_err(comb::runtime_error);
        }
        if name == "comb_search" && args["comb_id"] == "*" {
            return self.search_all(caller, args).await;
        }
        let (right, id, key) = parse_remote(&name, &mut args)?;
        let request = key.clone();
        let (call, allowed) = self
            .with(move |core| {
                core.atomic(|core| {
                    let agent = active(core, &caller)?;
                    let s = Scope::read(core.store().distributed())?;
                    let allowed = id.federation==s.network && id.kind==Kind::Comb && s.member(id.issuer)?;
                    let claim = provenance(&s, &agent)?;
                    let mut call = Call {
                        comb_id: id,
                        claim,
                        right,
                        operation: None,
                        arguments: args,
                    };
                    if let Some(key) = request {
                        s.reserve_call(&agent.id, &key, &mut call, allowed)?;
                        call.arguments
                            .as_object_mut()
                            .ok_or_else(invalid)?
                            .remove("request_id");
                    }
                    if !request_fits(&call) {
                        return Err(crate::error::Error::invalid_request("Remote Comb requests are limited to 1 MiB including the envelope. Shorten the text."));
                    }
                    Ok((call, allowed))
                })
            })
            .await
            .map_err(comb::runtime_error)?;
        self.submit_remote(call, allowed, key).await
    }
    async fn submit_remote(
        &self,
        call: Call,
        allowed: bool,
        key: Option<String>,
    ) -> comb::Result<Value> {
        let right = call.right;
        let peer = call.comb_id.issuer;
        let operation = call.operation.as_ref().map(ToString::to_string);
        let local = Some(peer) == self.local_slot;
        let permit = (!local).then(|| self.comb_slots.clone().try_acquire_owned());
        let answer = if local && allowed {
            Some(Answer::Knowledge(
                self.answer_knowledge(peer, call.clone()).await,
            ))
        } else if matches!(permit, Some(Err(_))) {
            Some(Answer::Knowledge(Outcome::Busy))
        } else if allowed {
            self.dispatch_probe(
                peer,
                Lookup::Knowledge {
                    call: Box::new(call.clone()),
                },
            )
            .await
            .unwrap_or(Some(Answer::Knowledge(Outcome::Unavailable)))
        } else {
            Some(Answer::Knowledge(Outcome::Forbidden))
        };
        let mut result = match answer {
            Some(Answer::Knowledge(Outcome::ResultTooLarge)) if right.writes() => {
                Outcome::Uncertain
            }
            Some(Answer::Knowledge(outcome)) => projection::received(&call, outcome),
            _ if right.writes() => Outcome::Uncertain,
            _ => Outcome::Unavailable,
        };
        if let Some(op) = operation.clone()
            && !matches!(
                result,
                Outcome::Success { .. } | Outcome::Removed | Outcome::Uncertain
            )
        {
            // Attempts counts every possibly submitted write. Only our own
            // confirmed refusal can release one. Losing a prior reply, or an
            // interrupted turn, cannot be undone by a later admission error.
            let unresolved = self
                .with(move |core| release_remote(core.store().distributed(), &op))
                .await;
            // These three replies are sent only after the owner confirms
            // this attempt and has no earlier ambiguous submission.
            let retained = match unresolved {
                Ok(count) => count != 0,
                Err(error) => {
                    tracing::warn!(name:"federation.comb_settlement_failed",
                        error=&error as &(dyn std::error::Error+'static),decision="retain_attempt");
                    true
                }
            };
            if retained
                && !matches!(
                    result,
                    Outcome::Conflict
                        | Outcome::Invalid
                        | Outcome::Missing
                        | Outcome::WriteError { .. }
                )
            {
                result = Outcome::Uncertain;
            }
        }
        result.hosted(right, key, operation)
    }
}
impl Scope<'_> {
    fn reserve_call(&self, agent: &str, key: &str, call: &mut Call, allowed: bool) -> Result<()> {
        let hash = digest(&(&call.comb_id, call.right, &call.arguments))?;
        let prior=self.db.query_row("SELECT destination,digest,operation,claim FROM dh_knowledge_keys WHERE agent=?1 AND request=?2",params![agent,key],
            |r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,Option<String>>(3)?))).optional().runtime()?;
        if let Some((store, saved, id, claim)) = prior {
            if store != call.comb_id.to_string() || saved.as_ref() != Some(&hash) {
                return Err(conflict());
            }
            call.operation = Some(id.ok_or_else(conflict)?.parse()?);
            call.claim = decode(&claim.ok_or_else(conflict)?)?;
            self.db.execute("UPDATE dh_knowledge_keys SET attempts=attempts+1 WHERE agent=?1 AND request=?2",params![agent,key]).runtime()?;
            return Ok(());
        }
        if !allowed {
            return Err(denied());
        }
        let serial = self
            .db
            .query_row(
                "UPDATE dh_node SET used=used+1 WHERE id=1 RETURNING used",
                [],
                |r| r.get(0),
            )
            .runtime()?;
        let operation = self.id(self.slot, Kind::Operation, serial);
        self.db
            .execute(
                "INSERT INTO dh_knowledge_keys VALUES(?1,?2,?3,?4,?5,?6,1)",
                params![
                    agent,
                    key,
                    call.comb_id.to_string(),
                    hash,
                    operation.to_string(),
                    encode(&call.claim)?
                ],
            )
            .runtime()?;
        call.operation = Some(operation);
        Ok(())
    }
}
fn parse_remote(name: &str, args: &mut Value) -> comb::Result<(Right, Id, Option<String>)> {
    let bad = || {
        comb::Error::new(
            "forbidden",
            "Choose a permitted operation and qualified comb_id from hive_combs.",
        )
    };
    let right = Right::from_tool(name).ok_or_else(bad)?;
    let id: Id = args
        .as_object_mut()
        .and_then(|a| a.remove("comb_id"))
        .and_then(|v| v.as_str().map(str::to_owned))
        .ok_or_else(bad)?
        .parse()
        .map_err(comb::runtime_error)?;
    let key = args
        .get("request_id")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if right.writes() && key.is_none() {
        return Err(comb::Error::new(
            "missing_request_id",
            "Remote writes require an explicit request_id.",
        ));
    }
    // Strictly parse before allocating anything. Never use the native callback ID.
    let op = mcp::operation(name, args.clone(), None)?;
    if op.request_id() != key.as_deref() {
        return Err(bad());
    }
    Ok((right, id, key))
}
fn uncertain(key: Option<String>, operation: Option<String>) -> comb::Error {
    comb::Error::new(
        "uncertain",
        "Retry with identical arguments, comb_id and request_id to recover this result.",
    )
    .remote(key, operation, true)
}
fn decode_error(error: Value) -> Option<comb_protocol::Error> {
    serde_json::from_value(error)
        .inspect_err(|cause| {
            crate::observability::observation_failed("hosted_comb_remote_error", cause);
        })
        .ok()
}
fn mesh_input(right: Right, input: &hive_input::InputError) -> Option<hive_input::InputError> {
    use comb_protocol::service::input::mutation::Write;
    let kind = Write::named(right.tool().strip_prefix("comb_")?)?;
    if !std::iter::once("")
        .chain(kind.fields().iter().copied())
        .any(|field| kind.pointer(field, true) == input.field())
    {
        return None;
    }
    let mut sample = kind.sample();
    crate::runtime::tool_registry::mesh_sample(&mut sample, true);
    hive_input::InputError::new(
        input.code(),
        format!(
            "{} Use a fresh request_id if you change the input.",
            input.message()
        ),
        input.field(),
        input.expected(),
        vec![format!("{} {sample}", right.tool())],
    )
    .inspect_err(|cause| crate::observability::observation_failed("comb_input_metadata", cause))
    .ok()
}
fn write_refusal(
    error: Value,
    right: Right,
    key: Option<String>,
    operation: Option<String>,
) -> comb::Error {
    let Some(native) = decode_error(error) else {
        return uncertain(key, operation);
    };
    if native.file_committed || operation.is_none() {
        return uncertain(key, operation);
    }
    if let Some(input) = native.input() {
        if let Some(mapped) = mesh_input(right, input)
            && let Some(operation_id) = operation.clone()
        {
            let mut error = comb_protocol::Error::from(mapped);
            error.request_id = key;
            return comb::Error::Remote {
                error: Box::new(error),
                operation_id,
            };
        }
        return uncertain(key, operation);
    }
    comb::Error::new(
        native.code.as_str(),
        format!(
            "{} Use a fresh request_id if you change the input.",
            native.message
        ),
    )
    .remote(key, operation, false)
}
impl Outcome {
    fn hosted(
        self,
        right: Right,
        key: Option<String>,
        operation: Option<String>,
    ) -> comb::Result<Value> {
        let (code, message, uncertain) = match self {
            Self::Success { mut value } => {
                if !value.is_object() {
                    return Err(comb::Error::new(
                        "invalid_response",
                        "Malformed remote Comb response.",
                    )
                    .remote(key, operation.clone(), operation.is_some()));
                }
                if let Some(key) = key {
                    value["request_id"] = json!(key);
                    value["operation_id"] = json!(operation);
                }
                return Ok(value);
            }
            Self::ReadError { error } if operation.is_none() => {
                return Err(decode_error(error).map_or_else(
                    || comb::Error::new("invalid_response", "Malformed remote Comb error."),
                    comb::Error::from,
                ));
            }
            Self::WriteError { error } => return Err(write_refusal(error, right, key, operation)),
            Self::ReviewerRequired => (
                "forbidden",
                "The Comb owner must grant your role review access on this bridge.",
                false,
            ),
            Self::Conflict => (
                "conflict",
                "Read the current revision and use a fresh key.",
                false,
            ),
            Self::Capacity => (
                "comb_capacity",
                "Remote Comb has too many unresolved writes. Resolve earlier writes and retry the same key.",
                false,
            ),
            Self::Busy => (
                "comb_busy",
                "Comb is busy. Retry the identical request.",
                false,
            ),
            Self::Forbidden => (
                "forbidden",
                "Remote Comb permission or binding is unavailable.",
                false,
            ),
            Self::Invalid => ("invalid_request", "Comb refused this input.", false),
            Self::Missing => ("not_found", "The remote page does not exist.", false),
            Self::Removed => (
                "result_removed",
                "The earlier write succeeded but its result was removed.",
                true,
            ),
            Self::ReadError { .. } | Self::Uncertain => return Err(uncertain(key, operation)),
            Self::ResultTooLarge => (
                "result_too_large",
                "The remote Comb result exceeds 2 MiB. Reduce limit or graph depth, page with after where available, or read it locally.",
                false,
            ),
            Self::Unavailable => (
                "comb_unavailable",
                "The remote Comb service is unavailable.",
                false,
            ),
        };
        Err(comb::Error::new(code, message).remote(key, operation, uncertain))
    }
}

#[test]
fn refusal_releases_one_attempt_and_preserves_failed_accounting() {
    let tmp = crate::runtime::test_directory();
    let db = crate::runtime::open_for_enrollment(&tmp.path().join("runtime.sqlite")).unwrap();
    let local = LocalKey {
        agent: "a".into(),
        key: "k".into(),
        hash: "h".into(),
    };
    assert!(local.release(&db).is_err());
    assert!(release_remote(&db, "o").is_err());
    db.execute_batch("INSERT INTO dh_knowledge_keys VALUES('a','k','store','h',NULL,NULL,2),
        ('b','k','store','h','o',NULL,2);
        CREATE TEMP TRIGGER block BEFORE UPDATE ON dh_knowledge_keys BEGIN SELECT RAISE(ABORT,'busy'); END;").unwrap();
    assert!(local.release(&db).is_err());
    assert!(release_remote(&db, "o").is_err());
    db.execute_batch("DROP TRIGGER block").unwrap();
    let digest = || {
        db.query_row(
            "SELECT digest FROM dh_knowledge_keys WHERE agent='a'",
            [],
            |r| r.get::<_, Option<String>>(0),
        )
        .unwrap()
    };
    local.release(&db).unwrap();
    assert_eq!(digest().as_deref(), Some("h"));
    assert_eq!(release_remote(&db, "o").unwrap(), 1);
    local.release(&db).unwrap();
    assert_eq!(digest(), None);
    assert_eq!(release_remote(&db, "o").unwrap(), 0);
    assert!(local.release(&db).is_err());
    assert!(release_remote(&db, "o").is_err());
}

#[test]
fn encoded_mesh_request_budgets_include_lookup_overhead() {
    let id = |kind| {
        format!("dh1.{}.1.{kind}.1", "a".repeat(32))
            .parse()
            .unwrap()
    };
    let mut call = Call {
        comb_id: id("c"),
        claim: Claim {
            agent: id("a"),
            execution: id("e"),
            turn: id("t"),
            role: None,
        },
        right: Right::Put,
        operation: Some(id("o")),
        arguments: json!({"markdown":""}),
    };
    let overhead = crate::runtime::api::encoded_len(&(
        u64::MAX,
        Lookup::Knowledge {
            call: Box::new(call.clone()),
        },
    ));
    call.arguments["markdown"] = json!("a".repeat(MAX_REQUEST - overhead));
    assert!(request_fits(&call));
    call.arguments["markdown"] = json!("a".repeat(MAX_REQUEST - overhead + 1));
    assert!(!request_fits(&call));
    call.arguments["markdown"] = json!("\\\"".repeat(MAX_REQUEST / 3));
    assert!(!request_fits(&call));
}
