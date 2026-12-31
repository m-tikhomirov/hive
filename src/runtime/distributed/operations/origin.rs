use super::*;
use api::pagination::{number, rows};

impl Scope<'_> {
    pub(in crate::runtime::distributed) fn spawn_peer(&self, args: &api::SpawnArgs) -> Result<i64> {
        let alias = args.node.required(Op::Spawn, "/node")?;
        self.db
            .query_row(
                "SELECT slot FROM dh_peers WHERE alias=?1 AND slot<>?2",
                params![alias, self.slot],
                |r| r.get(0),
            )
            .optional()
            .runtime()?
            .ok_or_else(|| {
                Op::Spawn.error(
                    hive_input::Code::InvalidValue,
                    "/node",
                    "an active remote alias listed by hivectl nodes",
                )
            })
    }
}

impl RequestEnvelope {
    pub(in crate::runtime::distributed) fn spawn_change(
        &self,
        args: &api::SpawnArgs,
        joined: bool,
        hosted: bool,
    ) -> Result<Change> {
        remote_spawn_fields(self, args)?;
        let a = args;
        let one_shot = a.one_shot()?;
        Ok(Change::Spawn {
            one_shot,
            collection: if joined && !one_shot {
                Some(Collection::Turn)
            } else {
                (one_shot || hosted).then_some(Collection::Task)
            },
            project: a.project.required(Op::Spawn, "/project")?.into(),
            role: a.role.required(Op::Spawn, "/role")?.into(),
            body: a.body.required(Op::Spawn, "/body")?.into(),
            name: a.name()?.map(str::to_owned),
            sandbox: a
                .sandbox
                .optional(Op::Spawn, "/sandbox", "a supported sandbox mode")?
                .copied(),
        })
    }
}
fn remote_spawn_fields(request: &RequestEnvelope, args: &api::SpawnArgs) -> Result<()> {
    use hive_input::Code;
    for (field, present) in [
        ("/from_agent", !args.from_agent.is_missing()),
        ("/cwd", !args.cwd.is_missing()),
        ("/preset", !args.preset.is_missing()),
        ("/provider", !args.provider.is_missing()),
        ("/auth", !args.auth.is_missing()),
        ("/instructions", !args.instructions.is_missing()),
        ("/model", !args.model.is_missing()),
        ("/effort", !args.effort.is_missing()),
        ("/options", !args.options.is_missing()),
        ("/config", !args.config.is_missing()),
        ("/api_fallback", !args.api_fallback.is_missing()),
    ] {
        if present {
            return Err(Op::Spawn.error(
                Code::ConflictingArguments,
                field,
                "omit this local-only option for a remote spawn",
            ));
        }
    }
    request.remote_enum(Op::Spawn, "sandbox", "a sandbox mode string")?;
    request.remote_enum(Op::Spawn, "lifetime", "the string independent")?;
    if !args.lifetime.is_missing() && args.lifetime.copied() != Some(Lifetime::Independent) {
        return Err(Op::Spawn.error(
            Code::InvalidValue,
            "/lifetime",
            "independent for remote workers",
        ));
    }
    request.remote_fields(
        Op::Spawn,
        &[
            "node",
            "project",
            "role",
            "body",
            "name",
            "sandbox",
            "lifetime",
            "attachments",
            "one_shot",
        ],
    )
}

enum Start {
    Local,
    Read(i64, Operation),
    Prepare(i64, Intent),
    Resume(i64, Token),
    Done(Value),
}
struct Origin {
    caller: Caller,
    request_id: String,
    fingerprint: String,
    slot: Option<super::super::collection::BatchSlot>,
}
impl Origin {
    fn prior(&self, core: &Core) -> Result<Option<Start>> {
        if self.slot.is_some() {
            return Ok(None);
        }
        let name = self.caller.name();
        let Some(record) =
            core.store()
                .prior_protocol(name, &self.request_id, &self.fingerprint, 3)?
        else {
            return Ok(None);
        };
        let id = record["operation_id"].as_str().ok_or_else(invalid)?;
        let (peer, token, response) = core
            .store()
            .distributed()
            .query_row(
                "SELECT peer,token,response FROM dh_operations WHERE id=?1",
                [id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .runtime()?;
        Ok(Some(match response {
            Some(value) => Start::Done(unpack(&value)?),
            None => Start::Resume(peer, unpack(&token)?),
        }))
    }
    fn remember(&self, core: &Core, peer: i64, intent: &Intent, nonce: String) -> Result<Token> {
        let scope = Scope::read(core.store().distributed())?;
        let serial = scope
            .db
            .query_row(
                "UPDATE dh_node SET used=used+1 WHERE id=1 RETURNING used",
                [],
                |r| r.get(0),
            )
            .runtime()?;
        let id = scope.id(scope.slot, Kind::Operation, serial);
        let token = Token {
            id,
            nonce,
            digest: digest(intent)?,
        };
        scope
            .db
            .execute(
                "INSERT INTO dh_operations(id,peer,token,sender,cursor) VALUES(?1,?2,?3,?4,?5)",
                params![
                    token.id.to_string(),
                    peer,
                    packed(&token)?,
                    self.caller.name(),
                    serial
                ],
            )
            .runtime()?;
        let standalone = self.slot.as_ref().is_none_or(|s| s.member.is_none())
            && matches!(
                intent.change,
                Change::Spawn {
                    collection: Some(_),
                    ..
                }
            );
        if standalone || self.slot.is_some() {
            let expected = match &intent.change {
                Change::Spawn { .. } => json!({"op":"spawn"}),
                Change::Control {
                    target,
                    action: Permission::Terminate,
                } => json!({"op":"terminate","target":target}),
                Change::Live { target, mode, .. } => {
                    json!({"op":"send","target":target,"mode":mode})
                }
                _ => return Err(denied()),
            };
            scope
                .db
                .execute(
                    "UPDATE dh_operations SET recovery=?2,standalone=?3 WHERE id=?1",
                    params![token.id.to_string(), packed(&expected)?, standalone],
                )
                .runtime()?;
        }
        if let Some(slot) = &self.slot {
            slot.record_token(scope.db, &token.id)?;
            return Ok(token);
        }
        core.store().remember_protocol(
            self.caller.name(),
            &self.request_id,
            &self.fingerprint,
            &json!({"operation_id":token.id}),
            3,
        )?;
        Ok(token)
    }
    fn authorize(&self, core: &Core, peer: i64, change: Change) -> Result<Intent> {
        let scope = Scope::read(core.store().distributed())?;
        if peer == scope.slot || !scope.member(peer)? || self.caller.is_system() {
            return Err(denied());
        }
        let mut ceiling = Sandbox::FullAccess;
        let agent = if let Some(local) = self.caller.agent_id() {
            if !matches!(
                change,
                Change::Spawn { .. }
                    | Change::Live { .. }
                    | Change::Control {
                        action: Permission::Terminate,
                        ..
                    }
            ) {
                return Err(denied());
            }
            let agent = self.caller.checked_agent(core.store())?;
            crate::runtime::core::eligible(&agent)?;
            if agent.control.is_some() || agent.turn_id.is_none() || agent.redirect_pending {
                return Err(denied());
            }
            let id = crate::federation::directory::agent_id(scope.db, local)?;
            if !core.config().runtime.allow_spawn_widening {
                ceiling = agent.sandbox;
            }
            Some(id)
        } else {
            if !self.caller.is_human() {
                return Err(denied());
            }
            None
        };
        Ok(Intent {
            files: Vec::new(),
            agent,
            ceiling,
            change,
        })
    }
    fn resolve(&self, core: &Core, request: &RequestEnvelope) -> Result<Start> {
        self.caller.check(core)?;
        let scope = Scope::read(core.store().distributed())?;
        if let Some(owner) = self.caller.agent_id()
            && core.store().agent_catalog(owner)?.number() < 3
        {
            return Err(denied());
        }
        if matches!(request.request, Request::Spawn(_)) {
            return self.spawn(core, request, &scope);
        }
        let Some(target) = address(&request.request) else {
            return Ok(Start::Local);
        };
        let (kind, field) = address_kind(&request.request);
        let id = scope.requested(target, kind, field)?;
        if id.issuer == scope.slot {
            return Ok(Start::Local);
        }
        if !self.caller.is_human()
            && !matches!(
                request.request,
                Request::Status(_) | Request::Read(_) | Request::Terminate(_) | Request::Send(_)
            )
        {
            return Err(denied());
        }
        self.for_target(core, request, id)
    }
    fn spawn(&self, core: &Core, request: &RequestEnvelope, scope: &Scope<'_>) -> Result<Start> {
        let Request::Spawn(a) = &request.request else {
            return Err(invalid());
        };
        if let Some(prior) = self.prior(core)? {
            return Ok(prior);
        }
        let change = request.spawn_change(
            a,
            self.slot.as_ref().is_some_and(|s| s.member.is_some()),
            self.caller.agent_id().is_some(),
        )?;
        let peer = scope.spawn_peer(a)?;
        Ok(Start::Prepare(peer, self.authorize(core, peer, change)?))
    }
    fn mutation(&self, core: &Core, request: &RequestEnvelope, id: Id) -> Result<Start> {
        let peer = id.issuer;
        let r = &request.request;
        if let Some(prior) = self.prior(core)? {
            return Ok(prior);
        }
        if !Scope::read(core.store().distributed())?.member(peer)? {
            return Err(denied());
        }
        let change = match r {
            Request::Send(a) if id.kind == Kind::Agent => {
                request.remote_fields(
                    Op::Send,
                    &["target", "mode", "body", "attachments", "delay_seconds"],
                )?;
                request.remote_enum(Op::Send, "mode", "steer or redirect")?;
                crate::runtime::scheduled::delay(a)?;
                let mode = a.delivery_mode()?.ok_or_else(denied)?;
                Change::Live {
                    target: id,
                    mode,
                    body: a.body.required(Op::Send, "/body")?.into(),
                }
            }
            Request::Respond(a) if id.kind == Kind::Approval => {
                request
                    .remote_fields(Op::Control, &["approval_id", "action", "content", "reason"])?;
                request.remote_enum(Op::Control, "action", "an approval action string")?;
                crate::runtime::core::approvals::check_response(a)?;
                Change::Respond { args: a.clone() }
            }
            Request::Stop(_)
            | Request::Resume(_)
            | Request::Interrupt(_)
            | Request::Terminate(_)
                if id.kind == Kind::Agent =>
            {
                request.remote_fields(Op::Control, &["target"])?;
                Change::Control {
                    target: id,
                    action: match r {
                        Request::Stop(_) => Permission::Stop,
                        Request::Resume(_) => Permission::Resume,
                        Request::Interrupt(_) => Permission::Interrupt,
                        Request::Terminate(_) => Permission::Terminate,
                        _ => return Err(denied()),
                    },
                }
            }
            _ => return Err(denied()),
        };
        Ok(Start::Prepare(peer, self.authorize(core, peer, change)?))
    }
    fn for_target(&self, core: &Core, request: &RequestEnvelope, id: Id) -> Result<Start> {
        let peer = id.issuer;
        let op = match &request.request {
            Request::Status(a) if id.kind == Kind::Agent => {
                remote_status(a)?;
                Operation::Status { target: id }
            }
            Request::Attach(a) if id.kind == Kind::Agent => {
                let after = a
                    .after
                    .optional(Op::Attach, "/after", "event cursor")?
                    .copied();
                let before = a
                    .before
                    .optional(Op::Attach, "/before", "event cursor")?
                    .copied();
                if before == Some(0) || before.is_some() && after.is_some() {
                    return Err(Op::Attach.error(
                        hive_input::Code::InvalidValue,
                        "/before",
                        "a positive cursor without after",
                    ));
                }
                Operation::Attach {
                    target: id,
                    after,
                    before,
                    limit: number(&a.limit, 100, "/limit")
                        .and_then(rows)
                        .map_err(|e| Op::Attach.error(e.code, e.field, e.expected))?,
                }
            }
            Request::Read(a) if id.kind == Kind::Artifact => Operation::Output {
                id,
                offset: number(&a.after, 0, "/after")
                    .map_err(|e| e.for_request(&request.request))?,
                limit: number(&a.limit, 65536, "/limit")
                    .and_then(api::pagination::bytes)
                    .map_err(|e| e.for_request(&request.request))?,
            },
            Request::Read(a) if id.kind == Kind::Agent => Operation::History {
                target: id,
                after: i64::try_from(
                    number(&a.after, 0, "/after").map_err(|e| e.for_request(&request.request))?,
                )
                .map_err(|e| {
                    Op::Read
                        .error(
                            hive_input::Code::OutOfRange,
                            "/after",
                            "an event cursor no larger than 9223372036854775807",
                        )
                        .with_source(e)
                })?,
                limit: crate::convert::capped_i64(
                    number(&a.limit, 100, "/limit")
                        .and_then(rows)
                        .map_err(|e| e.for_request(&request.request))?,
                ),
            },
            Request::Approvals(a) if id.kind == Kind::Agent => approval_list(a, id)?,
            Request::Approval(_) if id.kind == Kind::Approval => Operation::Approval { id },
            _ => return self.mutation(core, request, id),
        };
        if !Scope::read(core.store().distributed())?.member(peer)? {
            return Err(denied());
        }
        Ok(Start::Read(peer, op))
    }
}
fn approval_list(a: &api::ApprovalsArgs, id: Id) -> Result<Operation> {
    let peer = id.issuer;
    let opts = a.options()?;
    Ok(Operation::Approvals {
        target: id.clone(),
        all: opts.all,
        limit: crate::convert::capped_i64(opts.limit),
        after: opts
            .after
            .map(|c| -> Result<_> {
                let cursor =
                    c.id.parse::<Id>()
                        .map_err(|e| bad_approval_cursor().with_source(e))?;
                if cursor.issuer != peer
                    || cursor.federation != id.federation
                    || cursor.kind != Kind::Approval
                {
                    return Err(bad_approval_cursor());
                }
                Ok((crate::convert::capped_i64(c.created_at), cursor))
            })
            .transpose()?,
    })
}
fn bad_approval_cursor() -> Error {
    api::ApprovalInput::List.error(
        hive_input::Code::InvalidValue,
        "/after/id",
        "the previous approval cursor from this agent's owner",
    )
}
fn address_kind(request: &Request) -> (Kind, &'static str) {
    match request {
        Request::Respond(_) | Request::Approval(_) => (Kind::Approval, "/approval_id"),
        Request::Read(a)
            if a.target
                .as_str()
                .is_some_and(|id| id.starts_with("artifact:")) =>
        {
            (Kind::Artifact, "/target")
        }
        Request::Approvals(_) => (Kind::Agent, "/agent"),
        _ => (Kind::Agent, "/target"),
    }
}
fn address(request: &Request) -> Option<&str> {
    match request {
        Request::Send(a)
            if matches!(
                a.mode.copied(),
                Some(DeliveryMode::Steer | DeliveryMode::Redirect)
            ) =>
        {
            a.target.as_str()
        }
        Request::Status(a) => a.target.as_str(),
        Request::Read(a) => a
            .target
            .as_str()
            .map(|id| id.strip_prefix("artifact:").unwrap_or(id)),
        Request::Attach(a) => a.target.as_str(),
        Request::Approvals(a) => a.agent.as_str(),
        Request::Approval(a) => a.approval_id.as_str(),
        Request::Respond(a) => a.approval_id.as_str(),
        Request::Stop(a) | Request::Resume(a) | Request::Interrupt(a) | Request::Terminate(a) => {
            a.target.as_str()
        }
        _ => None,
    }
    .filter(|s| s.starts_with("dh1."))
}
impl Shared {
    pub(in crate::runtime) async fn route_operation(
        &self,
        caller: &Caller,
        id: &str,
        args: &RequestEnvelope,
    ) -> Result<Option<Route>> {
        if let Request::Agents(a) = &args.request
            && !a.node.is_missing()
            && a.auth.is_missing()
            && a.parent.is_missing()
            && !a.stalled_requested()
        {
            return self.route_listing(caller.clone(), a.clone()).await;
        }
        if address(&args.request).is_none()
            && !matches!(&args.request,Request::Spawn(a) if !a.node.is_missing()||!a.project.is_missing())
        {
            return Ok(None);
        }
        // Local qualified reads must stay on the read connection.
        if let Some(target) = address(&args.request) {
            let (kind, field) = address_kind(&args.request);
            let address: Id = target
                .parse()
                .map_err(|e| references::invalid_identity(field, kind.code()).with_source(e))?;
            if self
                .peer_reader()?
                .directory(move |q| Ok(Scope::read(q.distributed())?.slot == address.issuer))
                .await?
            {
                return Ok(None);
            }
        }
        let origin = std::sync::Arc::new(Origin {
            caller: caller.clone(),
            request_id: id.into(),
            fingerprint: format!("dh-operation/1:{}", digest(&args.fingerprint())?),
            slot: None,
        });
        let start = self
            .with({
                let origin = origin.clone();
                let args = args.clone();
                move |core| origin.resolve(core, &args)
            })
            .await?;
        if !matches!(start, Start::Prepare(_, _) | Start::Resume(_, _)) {
            return self.dispatch_operation(start, origin, args).await;
        }
        let hub = self.clone();
        let args = args.clone();
        // Once a token exists, cancellation cannot abandon the only copy
        // of the in-flight decision. Crash recovery seals the durable token.
        tokio::spawn(async move { hub.dispatch_operation(start, origin, &args).await })
            .await
            .map_err(|e| busy().with_source(e))?
    }
    async fn read_operation(&self, peer: i64, op: Operation) -> Result<Option<Route>> {
        let fallback = match &op {
            Operation::Status { target } => Some(target.clone()),
            _ => None,
        };
        match self.rpc(peer, op).await {
            Ok(Reply::View { mut value }) => {
                if let Some(events) = value.get_mut("events").and_then(Value::as_array_mut) {
                    for event in events {
                        if let Some(id) = event["data"]["artifact"]["id"].as_str() {
                            let target = format!("artifact:{id}");
                            event["data"]["artifact"]["read_target"] = json!(target);
                        }
                    }
                }
                if value.get("agent").is_some() {
                    let alias: String = self
                        .peer_reader()?
                        .directory(move |q| {
                            q.distributed()
                                .query_row(
                                    "SELECT alias FROM dh_peers WHERE slot=?1",
                                    [peer],
                                    |r| r.get(0),
                                )
                                .runtime()
                        })
                        .await?;
                    value["agent"]["node"] = Value::String(alias);
                }
                Ok(Some(Route::Reply(value)))
            }
            Err(error) if let Some(target) = fallback => {
                self.peer_reader()?
                    .directory(move |q| {
                        let scope = Scope::read(q.distributed())?;
                        scope
                            .cached_status(&target, error)
                            .map(|v| Some(Route::Reply(v)))
                    })
                    .await
            }
            Err(e) => Err(e),
            _ => Err(denied()),
        }
    }
    pub(in crate::runtime::distributed) async fn snapshot_change(
        &self,
        caller: &Caller,
        request: &Request,
    ) -> Result<Option<(String, Vec<crate::federation::mail::Transfer>)>> {
        let Some(paths) = request.attachment_paths() else {
            return Ok(None);
        };
        let op = request.attachment_context();
        let Some(paths) = paths
            .optional(op, "/attachments", "an array of absolute path strings")?
            .filter(|p| !p.is_empty())
        else {
            return Ok(None);
        };
        if paths.len() > crate::limits::MAX_FILES {
            return Err(op.error(
                hive_input::Code::OutOfRange,
                "/attachments",
                "at most 10 remote attachments",
            ));
        }
        let caller = caller.clone();
        let paths = paths.clone();
        let (plan, lock) = self
            .with(move |core| {
                caller.check(core)?;
                Ok((
                    mail::export_plan(core, &caller, paths)?,
                    core.daemon_lock().clone(),
                ))
            })
            .await?;
        let slot = self
            .transfer_slots
            .clone()
            .try_acquire_owned()
            .map_err(|e| busy().with_source(e))?;
        tokio::task::spawn_blocking(move || {
            let _held = (lock, slot);
            plan.capture().map(Some)
        })
        .await
        .map_err(|e| invalid().with_source(e))?
    }
    async fn dispatch_operation(
        &self,
        start: Start,
        origin: std::sync::Arc<Origin>,
        args: &RequestEnvelope,
    ) -> Result<Option<Route>> {
        let (peer, token, intent) = match start {
            Start::Local => return Ok(None),
            Start::Read(peer, op) => return self.read_operation(peer, op).await,
            Start::Done(value) => return finished(value),
            Start::Resume(peer, token) => (peer, token, None),
            Start::Prepare(peer, mut intent) => {
                if origin.slot.is_none() {
                    intent.files = self
                        .snapshot_change(&origin.caller, &args.request)
                        .await?
                        .map(|(_, files)| files)
                        .unwrap_or_default();
                }
                // Limit the encoded operation before spending the request ID.
                if matches!(intent.change, Change::Spawn { .. } | Change::Live { .. })
                    && serde_json::to_vec(&intent)
                        .map_err(|e| invalid().with_source(e))?
                        .len()
                        > 1024 * 1024 - 1024
                {
                    return Err(args.request.attachment_context().error(
                        hive_input::Code::OutOfRange,
                        "/body",
                        "a remote operation below 1 MiB encoded",
                    ));
                }
                let Reply::Prepared { nonce } = self
                    .rpc(
                        peer,
                        Operation::Prepare {
                            digest: digest(&intent)?,
                            intent: intent.descriptor(),
                        },
                    )
                    .await?
                else {
                    return Err(denied());
                };
                if !crate::federation::id::canonical_uuid(&nonce) {
                    return Err(denied());
                }
                let next = self
                    .with(move |core| {
                        core.atomic(|core| {
                            origin.caller.check(core)?;
                            if let Some(prior) = origin.prior(core)? {
                                return Ok((prior, None));
                            }
                            let current = origin.authorize(core, peer, intent.change.clone())?;
                            if current.agent != intent.agent || current.ceiling != intent.ceiling {
                                return Err(denied());
                            }
                            let token = origin.remember(core, peer, &intent, nonce)?;
                            Ok((Start::Resume(peer, token), Some(intent)))
                        })
                    })
                    .await?;
                match next {
                    (Start::Resume(peer, token), intent) => (peer, token, intent),
                    (Start::Done(value), _) => return finished(value),
                    _ => return Err(invalid()),
                }
            }
        };
        let key = token.id.to_string();
        let result = self
            .finish_operation(peer, token, intent, &args.request)
            .await;
        if result.is_err() {
            let marked = self.with(move|core|{
                core.store().distributed().execute("UPDATE dh_operations SET recovering=1 WHERE id=?1 AND recovery IS NOT NULL AND response IS NULL",[key]).runtime()?;
                Ok(())
            }).await;
            return crate::observability::settle(result, marked, "operation_recovery_mark");
        }
        result
    }
    pub(in crate::runtime::distributed) async fn recover_operation(
        &self,
        peer: i64,
        key: Id,
    ) -> Result<()> {
        let row=self.peer_reader()?.directory(move|q|{
            q.distributed().query_row("SELECT token,recovery FROM dh_operations WHERE peer=?1 AND id=?2 AND response IS NULL AND recovering=1",
                params![peer,key.to_string()], |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional().runtime()
        }).await?;
        if let Some((token, expected)) = row {
            let expected = RequestEnvelope::new(unpack(&expected)?);
            match self
                .finish_operation(peer, unpack(&token)?, None, &expected.request)
                .await
            {
                Ok(_) => {}
                Err(e) if e.code() == "daemon_unavailable" => return Err(e),
                Err(e) => {
                    tracing::info!(name:"federation.operation_recovered",peer_slot=peer,code=e.code(),decision="sealed");
                }
            }
        }
        Ok(())
    }
    async fn finish_operation(
        &self,
        peer: i64,
        token: Token,
        intent: Option<Intent>,
        expected: &Request,
    ) -> Result<Option<Route>> {
        let op = match intent {
            Some(intent) => Operation::Apply {
                token: token.clone(),
                intent,
            },
            None => Operation::Seal {
                token: token.clone(),
            },
        };
        let Reply::Decided {
            token: confirmed,
            decision,
        } = self.rpc(peer, op).await?
        else {
            return Err(busy());
        };
        if token != confirmed {
            return Err(busy());
        }
        // After Apply/Seal, a local failure cannot tell us that nothing
        // happened. Preserve the original key until a decision is durable.
        let recipient = match decision.as_ref() {
            Decision::Spawned { agent_id, .. }
            | Decision::Sent {
                recipient: agent_id,
                ..
            } => Some(agent_id.serial),
            _ => None,
        };
        let view = decision
            .view(&token.id, peer, expected)
            .map_err(|error| unconfirmed(peer, "decision", error))?;
        let saved = self
            .with(move |core| {
                core.atomic(|core| {
                    let db = core.store().distributed();
                    let encoded = packed(&view)?;
                    let first=db.execute(
                        "UPDATE dh_operations SET response=?2,recipient=?3,message=CASE WHEN ?3 IS NOT NULL THEN json_extract(?2,'$.message_id') END WHERE id=?1 AND response IS NULL",
                        params![token.id.to_string(), encoded,recipient],
                    )
                    .runtime()?;
                    if first==1{
                        Scope::read(db)?.bind_operation(core,&token.id,peer,&view)?;
                    }
                    let retained: String = db
                        .query_row(
                            "SELECT response FROM dh_operations WHERE id=?1",
                            [token.id.to_string()],
                            |r| r.get(0),
                        )
                        .runtime()?;
                    if retained != encoded {
                        let concurrent: Value = unpack(&retained)?;
                        if concurrent["uncertain"] == "owner_retired" {
                            return Ok(concurrent);
                        }
                        return Err(denied());
                    }
                    Ok(view)
                })
            })
            .await
            .map_err(|error| unconfirmed(peer, "save_decision", error))?;
        finished(saved)
    }
}
fn unconfirmed(peer: i64, phase: &'static str, error: Error) -> Error {
    tracing::warn!(name:"federation.operation_unconfirmed",peer_slot=peer,phase=phase,code=error.code(),
        error=&error as &(dyn std::error::Error+'static),decision="reuse_request_id");
    busy().with_source(error)
}
fn finished(value: Value) -> Result<Option<Route>> {
    if value["uncertain"] == "owner_retired" {
        return Err(Error::remote_operation_uncertain(
            "The owner retired before confirming the operation. The outcome is uncertain. Do not resubmit this work.",
        ));
    }
    if let Some(reason) = value.get("refused") {
        Err(serde_json::from_value::<Refusal>(reason.clone())
            .map_err(|e| invalid().with_source(e))?
            .error())
    } else {
        Ok(Some(Route::Reply(value)))
    }
}
impl Decision {
    fn agrees(&self, request: &Request) -> bool {
        match (self, request) {
            (Self::Refused { .. }, _) | (Self::Spawned { .. }, Request::Spawn(_)) => true,
            (
                Self::Sent {
                    recipient, mode, ..
                },
                Request::Send(a),
            ) => {
                a.mode.copied() == Some(*mode)
                    && a.target.as_str() == Some(recipient.to_string().as_str())
            }
            (Self::Answered { approval_id, .. }, Request::Respond(a)) => {
                a.approval_id.as_str() == Some(approval_id.to_string().as_str())
            }
            (Self::Control { agent_id, action }, r) => {
                address(r) == Some(agent_id.to_string().as_str())
                    && matches!(
                        (action, r),
                        (Permission::Interrupt, Request::Interrupt(_))
                            | (Permission::Terminate, Request::Terminate(_))
                            | (Permission::Resume, Request::Resume(_))
                            | (Permission::Stop, Request::Stop(_))
                    )
            }
            _ => false,
        }
    }
    fn view(self, operation: &Id, peer: i64, expected: &Request) -> Result<Value> {
        if !self.agrees(expected) {
            return Err(denied());
        }
        let check = |id: &Id, kind| {
            id.federation == operation.federation && id.issuer == peer && id.kind == kind
        };
        Ok(match self {
            Self::Refused { reason } => json!({"refused":reason}),
            Self::Sent {
                message_id,
                recipient,
                mode,
            } if check(&recipient, Kind::Agent) && check(&message_id, Kind::Message) => {
                json!({"message_id":message_id,"recipient":recipient,"operation_id":operation,"delivery_state":"accepted","mode":mode})
            }
            Self::Spawned {
                agent_id,
                message_id,
            } if check(&agent_id, Kind::Agent) && check(&message_id, Kind::Message) => {
                json!({"agent_id":agent_id,"message_id":message_id,"operation_id":operation})
            }
            Self::Control { agent_id, action } if check(&agent_id, Kind::Agent) => {
                json!({"agent_id":agent_id,"action":action,"operation_id":operation})
            }
            Self::Answered {
                approval_id,
                recipient,
                message_id,
            } if check(&approval_id, Kind::Approval)
                && check(&recipient, Kind::Agent)
                && message_id
                    .as_ref()
                    .is_none_or(|id| check(id, Kind::Message)) =>
            {
                json!({"approval_id":approval_id,"recipient":recipient,"message_id":message_id,"state":"answered","operation_id":operation})
            }
            _ => return Err(denied()),
        })
    }
}

#[test]
fn apply_and_seal_require_the_original_request_identity() {
    let id = |kind, serial| Id {
        kind,
        serial,
        issuer: 2,
        federation: "c".repeat(32),
    };
    let target = id(Kind::Agent, 1);
    let request = RequestEnvelope::new(json!({"op":"stop","target":target})).request;
    let op = id(Kind::Operation, 1);
    let control = |serial, action| Decision::Control {
        agent_id: id(Kind::Agent, serial),
        action,
    };
    control(1, Permission::Stop).view(&op, 2, &request).unwrap();
    assert!(control(2, Permission::Stop).view(&op, 2, &request).is_err());
    assert!(
        control(1, Permission::Resume)
            .view(&op, 2, &request)
            .is_err()
    );
    let answer = |serial| Decision::Answered {
        approval_id: id(Kind::Approval, serial),
        recipient: target.clone(),
        message_id: None,
    };
    assert!(answer(1).view(&op, 2, &request).is_err());
    let request = RequestEnvelope::new(
        json!({"op":"respond","approval_id":id(Kind::Approval,1),"action":"accept"}),
    )
    .request;
    assert!(answer(2).view(&op, 2, &request).is_err());
    answer(1).view(&op, 2, &request).unwrap();
}

#[test]
fn object_shaped_remote_spawn_enums_are_not_strings() {
    for (field, unit) in [("sandbox", "full-access"), ("lifetime", "independent")] {
        let envelope = RequestEnvelope::new(
            json!({"op":"spawn","role":"worker","node":"peer","project":"example","body":"text",(field):{(unit):null}}),
        );
        let Request::Spawn(args) = &envelope.request else {
            panic!("spawn")
        };
        assert!(matches!(
            remote_spawn_fields(&envelope, args),
            Err(Error::Input { .. })
        ));
    }
}

#[test]
fn retirement_closes_only_operations_without_a_confirmation() {
    let tmp = crate::runtime::test_directory();
    let db = crate::runtime::open_for_enrollment(&tmp.path().join("runtime.sqlite")).unwrap();
    db.execute_batch("INSERT INTO dh_operations(id,peer,token,response) VALUES ('pending',1,'t',NULL),('done',1,'u','{}'),('other',2,'v',NULL)").unwrap();
    for _ in 0..2 {
        crate::federation::directory::retire_stream(&db, 1).unwrap();
        let response = |id: &str| {
            db.query_row(
                "SELECT response FROM dh_operations WHERE id=?1",
                [id],
                |r| r.get::<_, Option<String>>(0),
            )
            .unwrap()
        };
        let result = finished(unpack(&response("pending").unwrap()).unwrap());
        assert!(matches!(result,Err(e) if e.code()=="remote_operation_uncertain"));
        assert_eq!(response("done").as_deref(), Some("{}"));
        assert!(response("other").is_none());
    }
}

impl super::super::collection::BatchSlot {
    pub(in crate::runtime::distributed) fn intent(
        &self,
        core: &Core,
        caller: &Caller,
        item: &api::BatchOperation,
    ) -> Result<(i64, Intent)> {
        let origin = Origin {
            caller: caller.clone(),
            request_id: item.id.clone(),
            fingerprint: String::new(),
            slot: Some(self.clone()),
        };
        let Start::Prepare(peer, intent) = origin.resolve(core, &item.request)? else {
            return Err(denied());
        };
        Ok((peer, intent))
    }
    pub(in crate::runtime::distributed) async fn issue(
        self,
        hub: &Shared,
        caller: Caller,
        item: api::BatchOperation,
        (peer, intent): (i64, Intent),
    ) -> Result<()> {
        let origin = Origin {
            caller,
            request_id: item.id,
            fingerprint: String::new(),
            slot: Some(self),
        };
        hub.dispatch_operation(
            Start::Prepare(peer, intent),
            std::sync::Arc::new(origin),
            &item.request,
        )
        .await
        .map(|_| ())
    }
}
