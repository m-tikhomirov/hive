use super::*;
use api::pagination::{number, rows};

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
}
impl Origin {
    fn prior(&self, core: &Core) -> Result<Option<Start>> {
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
                "INSERT INTO dh_operations(id,peer,token) VALUES(?1,?2,?3)",
                params![token.id.to_string(), peer, packed(&token)?],
            )
            .runtime()?;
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
        let mut ceiling = Sandbox::FullAccess;
        let agent = if let Some(local) = self.caller.agent_id() {
            let Change::Spawn { project, .. } = &change else {
                return Err(denied());
            };
            let agent = self.caller.checked_agent(core.store())?;
            crate::runtime::core::eligible(&agent)?;
            if agent.control.is_some() || agent.turn_id.is_none() || agent.redirect_pending {
                return Err(denied());
            }
            let id = crate::federation::directory::agent_id(scope.db, local)?;
            let grant = core
                .config()
                .distributed
                .coordinators
                .iter()
                .find(|g| {
                    g.peer == peer
                        && g.project == *project
                        && g.agent.as_ref() == Some(&id)
                        && g.allow.contains(&Permission::Spawn)
                })
                .ok_or_else(denied)?;
            if self.caller.is_system()
                || !scope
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
            ceiling = if grant.sandbox.permits_child(agent.sandbox) {
                agent.sandbox
            } else {
                grant.sandbox
            };
            Some(id)
        } else {
            if !self.caller.is_human() || !scope.operator(scope.slot)? {
                return Err(denied());
            }
            None
        };
        Ok(Intent {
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
        let id: Id = target.parse()?;
        if id.issuer == scope.slot {
            return Ok(Start::Local);
        }
        if id.federation != scope.network {
            return Err(denied());
        }
        if !self.caller.is_human() || !scope.operator(scope.slot)? {
            return if matches!(request.request, Request::Status(_)) {
                Ok(Start::Local)
            } else {
                Err(denied())
            };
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
        let alias = a.node.required(Op::Spawn, "/node")?;
        let peer = scope
            .db
            .query_row(
                "SELECT slot FROM dh_peers WHERE alias=?1 AND slot<>?2",
                params![alias, scope.slot],
                |r| r.get(0),
            )
            .optional()
            .runtime()?
            .ok_or_else(denied)?;
        let raw = request.clone().into_raw();
        if raw.as_object().ok_or_else(invalid)?.keys().any(|k| {
            !matches!(
                k.as_str(),
                "op" | "node"
                    | "project"
                    | "role"
                    | "body"
                    | "name"
                    | "sandbox"
                    | "lifetime"
                    | "request_id"
            )
        }) || !a.lifetime.is_missing() && a.lifetime.copied() != Some(Lifetime::Independent)
        {
            return Err(denied());
        }
        let change = Change::Spawn {
            project: a.project.required(Op::Spawn, "/project")?.into(),
            role: a.role.required(Op::Spawn, "/role")?.into(),
            body: a.body.required(Op::Spawn, "/body")?.into(),
            name: a.name()?.map(str::to_owned),
            sandbox: a
                .sandbox
                .optional(Op::Spawn, "/sandbox", "a supported sandbox mode")?
                .copied(),
        };
        Ok(Start::Prepare(peer, self.authorize(core, peer, change)?))
    }
    fn for_target(&self, core: &Core, request: &RequestEnvelope, id: Id) -> Result<Start> {
        let peer = id.issuer;
        let op = match &request.request {
            Request::Status(a)
                if id.kind == Kind::Agent
                    && (a.instructions.is_missing() || a.instructions.copied() == Some(false)) =>
            {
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
                    return Err(invalid());
                }
                Operation::Attach {
                    target: id,
                    after,
                    before,
                    limit: rows(number(&a.limit, 100, "/limit")?)?,
                }
            }
            Request::Read(a) if id.kind == Kind::Agent => Operation::History {
                target: id,
                after: crate::convert::capped_i64(number(&a.after, 0, "/after")?),
                limit: crate::convert::capped_i64(rows(number(&a.limit, 100, "/limit")?)?),
            },
            Request::Approvals(a) if id.kind == Kind::Agent => {
                let opts = a.options()?;
                Operation::Approvals {
                    target: id,
                    all: opts.all,
                    limit: crate::convert::capped_i64(opts.limit),
                    after: opts
                        .after
                        .map(|c| -> Result<_> {
                            Ok((crate::convert::capped_i64(c.created_at), c.id.parse()?))
                        })
                        .transpose()?,
                }
            }
            Request::Approval(_) if id.kind == Kind::Approval => Operation::Approval { id },
            r => {
                if let Some(prior) = self.prior(core)? {
                    return Ok(prior);
                }
                let change = match r {
                    Request::Respond(a) if id.kind == Kind::Approval => {
                        Change::Respond { args: a.clone() }
                    }
                    _ if id.kind == Kind::Agent => Change::Control {
                        target: id,
                        action: match r {
                            Request::Stop(_) => Permission::Stop,
                            Request::Resume(_) => Permission::Resume,
                            Request::Interrupt(_) => Permission::Interrupt,
                            Request::Terminate(_) => Permission::Terminate,
                            _ => return Err(denied()),
                        },
                    },
                    _ => return Err(denied()),
                };
                return Ok(Start::Prepare(peer, self.authorize(core, peer, change)?));
            }
        };
        Ok(Start::Read(peer, op))
    }
}
fn address(request: &Request) -> Option<&str> {
    match request {
        Request::Status(a) => a.target.as_str(),
        Request::Read(a) => a.target.as_str(),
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
        if address(&args.request).is_none()
            && !matches!(&args.request,Request::Spawn(a) if !a.node.is_missing()||!a.project.is_missing())
        {
            return Ok(None);
        }
        // Local qualified reads must stay on the read connection.
        if let Some(target) = address(&args.request) {
            let address: Id = target.parse()?;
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
        });
        let start = self
            .with({
                let origin = origin.clone();
                let args = args.clone();
                move |core| origin.resolve(core, &args)
            })
            .await?;
        let (peer, token, intent) = match start {
            Start::Local => return Ok(None),
            Start::Read(peer, op) => {
                let fallback = matches!(op, Operation::Status { .. });
                return match self.rpc(peer, op).await {
                    Ok(Reply::View { value }) => Ok(Some(Route::Reply(value))),
                    Err(error) if fallback && error.code() != "remote_read_failed" => Ok(None),
                    Err(e) => Err(e),
                    _ => Err(denied()),
                };
            }
            Start::Done(value) => return finished(value),
            Start::Resume(peer, token) => (peer, token, None),
            Start::Prepare(peer, intent) => {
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
                            let intent = origin.authorize(core, peer, intent.change)?;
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
        self.finish_operation(peer, token, intent).await
    }
    async fn finish_operation(
        &self,
        peer: i64,
        token: Token,
        intent: Option<Intent>,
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
        let view = decision
            .view(&token.id, peer)
            .map_err(|error| unconfirmed(peer, "decision", error))?;
        let saved = self
            .with(move |core| {
                core.atomic(|core| {
                    let db = core.store().distributed();
                    let encoded = packed(&view)?;
                    db.execute(
                        "UPDATE dh_operations SET response=?2 WHERE id=?1 AND response IS NULL",
                        params![token.id.to_string(), encoded],
                    )
                    .runtime()?;
                    let retained: String = db
                        .query_row(
                            "SELECT response FROM dh_operations WHERE id=?1",
                            [token.id.to_string()],
                            |r| r.get(0),
                        )
                        .runtime()?;
                    if retained != encoded {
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
    if let Some(reason) = value.get("refused") {
        Err(serde_json::from_value::<Refusal>(reason.clone())
            .map_err(|e| invalid().with_source(e))?
            .error())
    } else {
        Ok(Some(Route::Reply(value)))
    }
}
impl Decision {
    fn view(self, operation: &Id, peer: i64) -> Result<Value> {
        let check = |id: &Id, kind| {
            id.federation == operation.federation && id.issuer == peer && id.kind == kind
        };
        Ok(match self {
            Self::Refused { reason } => json!({"refused":reason}),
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
