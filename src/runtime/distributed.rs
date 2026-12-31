//! Federation-aware protocol boundary. Legacy clients retain the local namespace.
//! Peer input never enters this path as a human or a local execution.
use super::{
    Shared,
    api::{AgentsArgs, InputContext as Op, Request, RequestEnvelope},
    caller::Caller,
    reader::Reader,
};
use crate::{
    error::Result,
    federation::{
        denied,
        directory::{FRESH, TTL},
        id::{Id, Kind},
        invalid,
    },
    sqlite::RuntimeResult as _,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

#[cfg(feature = "comb")]
mod knowledge;
#[cfg(feature = "comb")]
pub(super) use knowledge::CombOperations;
mod batch;
pub(super) use batch::MeshBatch;
mod collection;
mod listing;
mod mail;
mod observation;
mod operations;
pub(super) use operations::Principal;
mod references;
pub(super) use observation::Routes;
#[cfg(test)]
mod tests;
pub(super) use references::identity;
pub(super) enum Route {
    Reply(Value),
    Local(Box<RequestEnvelope>, bool),
}
fn not_enrolled() -> crate::error::Error {
    crate::error::Error::unsupported_operation(
        "This installation is not enrolled. Join a Distributed Hive network before requesting remote operations.",
    )
}
impl Shared {
    pub(in crate::runtime) async fn mesh_nodes(&self, caller: Caller) -> Result<Value> {
        if !self.enrolled {
            return Ok(json!({"nodes":[],"enrolled":false}));
        }
        self.peer_reader()?.directory(move|q|{
            caller.check_read(q)?;
            let db=q.distributed();
            let s=Scope::read(db)?;
            Ok(json!({"nodes":crate::federation::directory::members(db,false)?,"enrolled":true,"slot":s.slot,"federation":s.network}))
        }).await
    }
    pub(super) async fn route(
        &self,
        caller: &Caller,
        request_id: &str,
        request: RequestEnvelope,
        reader: Option<&Reader>,
    ) -> Result<Route> {
        let legacy = request.control_protocol.is_some_and(|n| n < 3);
        if let Request::Batch(args) = &request.request
            && self.batch_requires_routing(legacy, args)?
        {
            return self
                .route_batch(caller.clone(), request_id.to_owned(), request)
                .await
                .map(Route::Reply);
        }
        if !self.enrolled || legacy {
            if !legacy
                && matches!(&request.request, Request::Spawn(a) if !a.node.is_missing() || !a.project.is_missing())
            {
                return Err(not_enrolled());
            }
            if matches!(&request.request, Request::Agents(a) if !a.node.is_missing() || !a.directory_after.is_missing())
            {
                return Err(denied());
            }
            return Ok(Route::Local(Box::new(request), false));
        }
        if matches!(
            request.request,
            Request::Ping
                | Request::Shutdown
                | Request::Usage(_)
                | Request::Roles
                | Request::OptionsCatalog(_)
                | Request::AuthGroups
                | Request::AuthAvailability(_)
                | Request::LoginRestored(_)
                | Request::KeySource(_)
                | Request::VerifyAntigravity(_)
                | Request::SandboxProbe
                | Request::ClaudeSandboxProbe
        ) {
            return Ok(Route::Local(Box::new(request), false));
        }
        if caller.is_human()
            && let Request::Read(a) = &request.request
            && let Some(agent) = a.target.as_str().and_then(|t| t.strip_prefix("task:dh1."))
        {
            let agent = format!("dh1.{agent}");
            return self
                .peer_reader()?
                .directory(move |q| Scope::read(q.distributed())?.task_join(&agent))
                .await
                .map(Route::Reply);
        }
        if let Some(route) = self.route_operation(caller, request_id, &request).await? {
            return Ok(route);
        }
        if matches!(
            request.request,
            Request::Send(_)
                | Request::Messages(_)
                | Request::MessageResult(_)
                | Request::Output(_)
        ) && let Some(route) = self.route_mail(caller, request_id, &request).await?
        {
            return Ok(route);
        }
        if let Some(reader) = reader {
            return reader
                .directory(move |queries| prepare(queries, None, request))
                .await;
        }
        let caller = caller.clone();
        self.with(move |core| {
            caller.check(core)?;
            prepare(core.store(), caller.agent_id(), request)
        })
        .await
    }
    pub(super) async fn project(&self, mut value: Value) -> Result<Value> {
        self.with(move |core| {
            let scope = Scope::read(core.store().distributed())?;
            scope.output(&mut value, "")?;
            Ok(value)
        })
        .await
    }
}

impl Reader {
    pub(super) async fn project(&self, mut value: Value) -> Result<Value> {
        self.directory(move |queries| {
            Scope::read(queries.distributed())?.output(&mut value, "")?;
            Ok(value)
        })
        .await
    }
}
fn remote_status(a: &super::api::StatusArgs) -> Result<()> {
    if a.instructions
        .optional(Op::Status, "/instructions", "a boolean")?
        .copied()
        .unwrap_or(false)
    {
        return Err(Op::Status.error(
            hive_input::Code::ConflictingArguments,
            "/instructions",
            "omit instructions for a remote agent",
        ));
    }
    Ok(())
}
fn prepare(
    queries: &super::store::Queries,
    owner: Option<&str>,
    request: RequestEnvelope,
) -> Result<Route> {
    if let Some(id) = owner
        && queries.agent_catalog(id)?.number() < 3
    {
        super::client::admit_request(2, &request.request)?;
        return Ok(Route::Local(Box::new(request), false));
    }
    let scope = Scope::read(queries.distributed())?;
    if let Request::Agents(a) = &request.request {
        if a.auth.is_missing() && a.parent.is_missing() && !a.stalled_requested() {
            return scope.list(a).map(Route::Reply);
        }
        if !a.node.is_missing() || !a.directory_after.is_missing() {
            return Err(Op::Agents.error(
                hive_input::Code::ConflictingArguments,
                if a.node.is_missing() {
                    "/directory_after"
                } else {
                    "/node"
                },
                "omit directory options with parent, auth or stalled selectors",
            ));
        }
    }
    let version = request.control_protocol;
    let mut raw = request.into_raw();
    scope.input(&mut raw, owner.is_some())?;
    Ok(Route::Local(
        Box::new(RequestEnvelope::new(raw).with_control_protocol(version)),
        true,
    ))
}

pub(super) struct Scope<'a> {
    db: &'a Connection,
    slot: i64,
    network: String,
}
impl<'a> Scope<'a> {
    pub(super) fn read(db: &'a Connection) -> Result<Self> {
        db.query_row("SELECT federation,slot FROM dh_node WHERE id=1", [], |r| {
            Ok(Self {
                db,
                slot: r.get(1)?,
                network: r.get(0)?,
            })
        })
        .runtime()
    }
    fn parse(&self, text: &str, kind: Kind) -> Result<Id> {
        let id: Id = text.parse()?;
        if id.federation != self.network || id.kind != kind {
            return Err(invalid());
        }
        Ok(id)
    }
    fn member(&self, slot: i64) -> Result<bool> {
        self.db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM dh_peers WHERE slot=?1)",
                [slot],
                |r| r.get(0),
            )
            .runtime()
    }
    fn cached_status(&self, target: &Id, error: crate::error::Error) -> Result<Value> {
        if error.code() != "daemon_unavailable" {
            return Err(error);
        }
        let peer = target.issuer;
        let mut row = self
            .rows(Some(peer), (peer, target.serial - 1), 1)?
            .pop()
            .filter(|row| row["id"] == target.to_string())
            .ok_or(error)?;
        row["stale"] = json!(true);
        row["cached"] = json!(true);
        row["online"] = json!(false);
        Ok(json!({"remote":true,"agent":row}))
    }
    fn directory_query(&self, args: &AgentsArgs) -> Result<(Option<i64>, i64, i64, i64)> {
        use super::api::pagination::{number, rows};
        use hive_input::Code;
        let page =
            |e: super::api::pagination::InvalidPage| Op::Agents.error(e.code, e.field, e.expected);
        if number(&args.after, 0, "/after").map_err(page)? != 0
            || !args.after.is_missing()
                && (!args.node.is_missing() || !args.directory_after.is_missing())
        {
            return Err(Op::Agents.error(
                Code::ConflictingArguments,
                "/after",
                "omit after for the enrolled directory and use directory_after to continue",
            ));
        }
        let n = number(&args.limit, 200, "/limit")
            .and_then(rows)
            .map_err(page)?;
        let limit = i64::try_from(n).map_err(|e| invalid().with_source(e))?;
        let alias = args
            .node
            .optional(Op::Agents, "/node", "an enrolled node alias")?;
        let filter = alias
            .map(|name| {
                self.db
                    .query_row("SELECT slot FROM dh_peers WHERE alias=?1", [name], |r| {
                        r.get::<_, i64>(0)
                    })
                    .optional()
                    .runtime()?
                    .ok_or_else(|| {
                        Op::Agents.error(
                            Code::InvalidValue,
                            "/node",
                            "an active alias listed by hivectl nodes",
                        )
                    })
            })
            .transpose()?;
        let bad_cursor = || {
            Op::Agents.error(
                Code::InvalidValue,
                "/directory_after",
                "the last qualified agent ID on the previous directory page for this node",
            )
        };
        let cursor = args
            .directory_after
            .optional(
                Op::Agents,
                "/directory_after",
                "the last ID in the previous directory page",
            )?
            .map(|s| {
                self.parse(s, Kind::Agent)
                    .map_err(|e| bad_cursor().with_source(e))
            })
            .transpose()?;
        if let Some(cursor) = &cursor
            && (filter.is_some_and(|slot| slot != cursor.issuer) || !self.member(cursor.issuer)?)
        {
            return Err(bad_cursor());
        }
        let (slot, serial) = cursor.map_or((0, 0), |id| (id.issuer, id.serial));
        Ok((filter, slot, serial, limit))
    }
    fn list(&self, args: &AgentsArgs) -> Result<Value> {
        let (filter, slot, serial, limit) = self.directory_query(args)?;
        let mut agents = self.rows(filter, (slot, serial), limit + 1)?;
        let mut next = None;
        if i64::try_from(agents.len()).map_err(|e| invalid().with_source(e))? > limit {
            agents.pop();
            next = agents.last().map(|a| a["id"].clone());
        }
        Ok(json!({"agents":agents,"next_directory_after":next,"next_after":null}))
    }

    fn rows(
        &self,
        filter: Option<i64>,
        (mut slot, serial): (i64, i64),
        limit: i64,
    ) -> Result<Vec<Value>> {
        if let Some(f) = filter
            && slot == 0
        {
            slot = f;
        }
        let now = i64::try_from(crate::state::now()).map_err(|e| invalid().with_source(e))?;
        let mut statement=self.db.prepare_cached("
           SELECT b.issuer,b.serial,p.alias,json_extract(a.data,'$.name'),json_extract(a.data,'$.role'),a.state,?1,1,
                    coalesce(json_extract(a.data,'$.tool_catalog')=3,0),a.ended_at IS NOT NULL,
                    a.ended_at IS NULL AND coalesce(json_extract(a.data,'$.tool_catalog')=3,0)
             FROM dh_retained b CROSS JOIN dh_ids original ON original.kind='a' AND original.local=b.local
                AND original.issuer=b.issuer AND original.serial=b.serial
             CROSS JOIN dh_peers p ON p.slot=b.issuer CROSS JOIN agents a ON a.id=b.local
             WHERE b.issuer=?7 AND (?2 IS NULL OR b.issuer=?2) AND b.serial > CASE WHEN ?3=?7 THEN ?4 WHEN ?3<?7 THEN 0 ELSE 9223372036854775807 END
           UNION ALL
           SELECT d.owner,d.serial,p.alias,d.name,d.role,d.state,p.seen,p.connected,1,0,1
             FROM dh_directory d JOIN dh_peers p ON p.slot=d.owner
             WHERE p.seen BETWEEN ?1-?5 AND ?1 AND (?2 IS NULL OR p.slot=?2) AND (d.owner,d.serial)>(?3,?4)
           ORDER BY 1,2 LIMIT ?6").runtime()?;
        let page=statement.query_map(params![now,filter,slot,serial,TTL,limit,self.slot],|r|{
            let issuer=r.get::<_,i64>(0)?;
            let id=Id{federation:self.network.clone(),issuer,kind:Kind::Agent,serial:r.get(1)?};
            let seen=r.get::<_,i64>(6)?;
            let online=r.get::<_,bool>(7)? && now-seen<=FRESH;
            Ok(json!({"id":id,"node":r.get::<_,String>(2)?,"name":r.get::<_,Option<String>>(3)?,
                "role":r.get::<_,Option<String>>(4)?,"state":r.get::<_,String>(5)?,"remote":issuer!=self.slot,
                "observed_at":seen,"cached":issuer!=self.slot,"online":online,"stale":!online,"federation_capable":r.get::<_,bool>(8)?,
                "ended":r.get::<_,bool>(9)?,"exported":r.get::<_,bool>(10)?}))
        }).runtime()?.collect::<rusqlite::Result<Vec<_>>>().runtime()?;
        Ok(page)
    }
}

impl Scope<'_> {
    pub(in crate::runtime) fn combined_tree(
        &self,
        mut page: Value,
        combined: bool,
    ) -> Result<Value> {
        let label: String = self
            .db
            .query_row(
                "SELECT alias FROM dh_peers WHERE slot=?1",
                [self.slot],
                |r| r.get(0),
            )
            .runtime()?;
        page["nodes"] = json!(crate::federation::directory::members(self.db, false)?);
        let items = page["agents"].as_array_mut().ok_or_else(invalid)?;
        if !combined {
            return Ok(page);
        }
        for row in &mut *items {
            row["node"] = json!(label);
            row["online"] = json!(true);
        }
        let now = crate::convert::capped_i64(crate::state::now());
        let mut stmt=self.db.prepare_cached(
            "SELECT d.owner,d.serial,p.alias,d.name,d.role,d.state,p.connected AND p.seen>=?1-?2,
                    d.approval
             FROM dh_directory d JOIN dh_peers p ON d.owner=p.slot JOIN dh_peers local ON local.slot=?3
             WHERE p.seen BETWEEN ?1-?4 AND ?1 ORDER BY d.owner,d.serial LIMIT ?5").runtime()?;
        let room = super::read_api::TREE_ROWS.saturating_sub(items.len());
        let rows=stmt.query_map(params![now,FRESH,self.slot,TTL,i64::try_from(room+1).map_err(|e|invalid().with_source(e))?],|r|{
            let peer=r.get(0)?;
            let online=r.get::<_,bool>(6)?;
            let approval=r.get::<_,Option<i64>>(7)?.filter(|_|online).map(|n|self.id(peer,Kind::Approval,n));
            Ok(json!({"id":self.id(peer,Kind::Agent,r.get(1)?),"node":r.get::<_,String>(2)?,"online":online,
                "remote":true,"name":r.get::<_,Option<String>>(3)?,"role":r.get::<_,Option<String>>(4)?,
                "state":r.get::<_,String>(5)?,"approval_id":approval}))
        }).runtime()?;
        for (i, row) in rows.enumerate() {
            let row = row.runtime()?;
            if i == room {
                page["truncated"] = json!(true);
                break;
            }
            items.push(row);
        }
        Ok(page)
    }
}
