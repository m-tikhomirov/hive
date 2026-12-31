use super::*;
use crate::runtime::api::Response;
use std::sync::Arc;

impl Scope<'_> {
    pub(super) fn decision(&self, token: &Token) -> Result<Option<Decision>> {
        if !crate::federation::id::canonical_uuid(&token.nonce)
            || token.digest.len() != 64
            || !token.digest.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Err(denied());
        }
        let Some((saved, outcome)) = self
            .db
            .query_row(
                "SELECT token,response FROM dh_decisions WHERE id=?1",
                [token.id.to_string()],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .runtime()?
        else {
            return Ok(None);
        };
        if saved != packed(token)? {
            return Err(denied());
        }
        unpack(&outcome).map(Some)
    }
    pub(super) fn seal(&self, token: &Token, reason: Refusal) -> Result<Decision> {
        if let Some(saved) = self.decision(token)? {
            return Ok(saved);
        }
        // Missing, expired or never granted permits already exclude a late
        // Apply. Unsolicited lookups must not leave permanent ledger entries.
        let live = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM dh_permits WHERE peer=?1 AND nonce=?2 AND digest=?3 AND expires>unixepoch())",
            params![token.id.issuer,token.nonce,token.digest],|r|r.get::<_,bool>(0)).runtime()?;
        if !live {
            return Ok(Decision::Refused {
                reason: Refusal::Stale,
            });
        }
        let refusal = Decision::Refused { reason };
        self.record_decision(token, &refusal)?;
        Ok(refusal)
    }
    pub(super) fn record_decision(&self, token: &Token, decision: &Decision) -> Result<()> {
        self.db
            .execute(
                "INSERT INTO dh_decisions VALUES(?1,?2,?3)",
                params![token.id.to_string(), packed(token)?, packed(decision)?],
            )
            .runtime()?;
        self.db
            .execute(
                "DELETE FROM dh_permits WHERE nonce=?1 AND peer=?2",
                params![token.nonce, token.id.issuer],
            )
            .runtime()?;
        Ok(())
    }
    fn workspace(peer: i64, path: &std::path::Path) -> Result<(std::path::PathBuf, u64, u64)> {
        use std::os::unix::fs::MetadataExt;
        let unavailable = |error: std::io::Error| {
            tracing::warn!(name:"federation.workspace_unavailable",peer_slot=peer,phase="io",
                error=&error as &(dyn std::error::Error+'static),decision="deny");
            denied().with_source(error)
        };
        let canonical = path.canonicalize().map_err(unavailable)?;
        let metadata = path.symlink_metadata().map_err(unavailable)?;
        if canonical.as_os_str() != path.as_os_str() || !metadata.is_dir() {
            let phase = if canonical.as_os_str() == path.as_os_str() {
                "not_directory"
            } else {
                "not_canonical"
            };
            tracing::warn!(name:"federation.workspace_unavailable",peer_slot=peer,phase=phase,decision="deny");
            return Err(denied());
        }
        Ok((canonical, metadata.dev(), metadata.ino()))
    }
    fn agent_proof(agent: &Agent) -> Result<String> {
        digest(&(
            &agent.id,
            agent.state,
            &agent.execution_id,
            &agent.turn_id,
            &agent.last_attempted_turn,
            agent.reserved_turn.as_ref().map(|r| &r.message_id),
            &agent.control,
            agent.paused,
            agent.redirect_pending,
        ))
    }
    fn live_proof(agent: &Agent, mode: DeliveryMode) -> Result<String> {
        // A finished turn still names the input it consumed. This lets
        // redirect cross that finish only until a new reservation or claim.
        let current = agent.turn_id.as_ref().or_else(|| {
            if mode != DeliveryMode::Redirect {
                return None;
            }
            let last = agent.last_finished_turn.as_ref()?;
            (agent.execution_id.as_ref() == Some(&last.execution)
                && agent.last_attempted_turn.as_ref().map(|t| &t.message) == last.message.as_ref())
            .then_some(&last.turn)
        });
        digest(&(
            &agent.id,
            &agent.execution_id,
            current,
            &agent.last_attempted_turn,
            agent.reserved_turn.as_ref().map(|r| &r.message_id),
            &agent.control,
            agent.redirect_pending,
        ))
    }
    fn resolve_change(
        &self,
        core: &Core,
        peer: i64,
        intent: &Intent,
    ) -> Result<(RequestEnvelope, String)> {
        let config = core.config();
        if peer == self.slot || !self.member(peer)? {
            return Err(denied());
        }
        if let Some(id) = &intent.agent {
            self.verify(id, peer, Kind::Agent)?;
            if !matches!(
                intent.change,
                Change::Spawn { .. }
                    | Change::Live { .. }
                    | Change::Control {
                        action: Permission::Terminate,
                        ..
                    }
            ) {
                return Err(denied());
            }
        }
        if !intent.files.is_empty() {
            if !matches!(intent.change, Change::Spawn { .. } | Change::Live { .. }) {
                return Err(denied());
            }
            crate::federation::mail::transfer_size(&intent.files)?;
        }
        let (request, proof) = match &intent.change {
            Change::Live { target, mode, body } => {
                if *mode == DeliveryMode::NextTurn {
                    return Err(denied());
                }
                self.verify(target, self.slot, Kind::Agent)?;
                let agent = core.store().agent(&self.local(&target.to_string(), "a")?)?;
                if agent.tool_catalog.number() < 3 {
                    return Err(Refusal::Unsupported.error());
                }
                let args = api::SendArgs {
                    target: agent.id.clone().into(),
                    mode: (*mode).into(),
                    body: body.clone().into(),
                    ..Default::default()
                };
                (Request::Send(args), Self::live_proof(&agent, *mode)?)
            }
            Change::Spawn { .. } => Self::resolve_spawn(core, peer, intent)?,
            Change::Control { target, action } => {
                self.control_request(core, peer, target, *action)?
            }
            Change::Respond { args } => {
                let address = args.approval_id.as_str().ok_or_else(invalid)?;
                self.verify(&address.parse()?, self.slot, Kind::Approval)?;
                let id = self.local(address, "p")?;
                let approval = core.store().approval(&id)?;
                let agent = self.target(
                    core.store(),
                    peer,
                    &self.qualified(&approval.agent_id, "a")?.parse()?,
                )?;
                if approval.state != crate::approvals::ApprovalState::Pending {
                    return Err(Refusal::Closed.error());
                }
                let mut args = args.clone();
                args.approval_id = id.into();
                (
                    Request::Respond(args),
                    digest(&(
                        Self::agent_proof(&agent)?,
                        Self::workspace(peer, &agent.cwd)?,
                        approval,
                    ))?,
                )
            }
        };
        let stamp = digest(&(
            config.loaded.as_ref().ok_or_else(denied)?,
            proof,
            intent.descriptor(),
        ))?;
        let mut args = RequestEnvelope::from_request(request).with_control_protocol(Some(3));
        args.peer_files.clone_from(&intent.files);
        Ok((args, stamp))
    }

    fn control_request(
        &self,
        core: &Core,
        peer: i64,
        target: &Id,
        action: Permission,
    ) -> Result<(Request, String)> {
        let agent = self.target(core.store(), peer, target)?;
        let args = api::TargetArgs {
            target: agent.id.clone().into(),
        };
        let request = match action {
            Permission::Stop => Request::Stop(args),
            Permission::Resume => Request::Resume(args),
            Permission::Interrupt => Request::Interrupt(args),
            Permission::Terminate => Request::Terminate(args),
        };
        let workspace = if action == Permission::Resume {
            Some(Self::workspace(peer, &agent.cwd)?)
        } else {
            None
        };
        Ok((request, digest(&(Self::agent_proof(&agent)?, workspace))?))
    }
    fn resolve_spawn(core: &Core, peer: i64, intent: &Intent) -> Result<(Request, String)> {
        let config = core.config();
        let policy = &config.distributed;
        let Change::Spawn {
            one_shot,
            collection,
            project,
            role,
            body,
            name,
            sandbox,
        } = &intent.change
        else {
            return Err(denied());
        };

        if core
            .store()
            .distributed()
            .query_row("SELECT operator FROM dh_node", [], |r| r.get::<_, bool>(0))
            .runtime()?
        {
            return Err(denied());
        }
        let p = policy
            .projects
            .get(project)
            .ok_or_else(|| Selector::Project.error())?;
        if !p.roles.contains(role) {
            return Err(Selector::Role.error());
        }
        let chosen = sandbox.unwrap_or(config.roles.get(role).ok_or_else(denied)?.sandbox);
        if !p.sandbox.permits_child(chosen) || !intent.ceiling.permits_child(chosen) {
            return Err(if sandbox.is_some() {
                Selector::Sandbox
            } else {
                Selector::DefaultSandbox
            }
            .error());
        }
        // Hive stores the canonical cwd. Bind the actual directory as
        // well, so replacing it during preflight invalidates the permit.
        if *one_shot && *collection != Some(Collection::Task) {
            return Err(denied());
        }
        let args = api::SpawnArgs {
            one_shot: (*one_shot).into(),
            role: role.clone().into(),
            name: name.clone().map_or(api::Input::Missing, api::Input::Valid),
            body: body.clone().into(),
            lifetime: Lifetime::Independent.into(),
            sandbox: chosen.into(),
            cwd: p.cwd.clone().into(),
            ..Default::default()
        };
        Ok((
            Request::Spawn(Box::new(args)),
            digest(&(Self::workspace(peer, &p.cwd)?, role, chosen))?,
        ))
    }
    fn permit(
        &self,
        core: &Core,
        peer: i64,
        token: &Token,
        intent: &Intent,
    ) -> Result<RequestEnvelope> {
        self.verify(&token.id, peer, Kind::Operation)?;
        if token.digest != digest(intent)? || self.decision(token)?.is_some() {
            return Err(denied());
        }
        let (request, proof) = self.resolve_change(core, peer, intent)?;
        let granted=self.db.query_row("SELECT EXISTS(SELECT 1 FROM dh_permits WHERE peer=?1 AND nonce=?2 AND digest=?3 AND proof=?4 AND expires>unixepoch())",
            params![peer,token.nonce,token.digest,proof],|r|r.get::<_,bool>(0)).runtime()?;
        if !granted {
            if matches!(
                intent.change,
                Change::Live {
                    mode: DeliveryMode::Steer,
                    ..
                }
            ) {
                return Err(Refusal::StaleTurn.error());
            }
            return Err(Refusal::Stale.error());
        }
        Ok(request)
    }
}
impl Core {
    pub(super) fn prepare_peer(
        &self,
        peer: i64,
        intent: &Intent,
        fingerprint: &str,
    ) -> Result<Reply> {
        if fingerprint.len() != 64 || !fingerprint.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(denied());
        }
        let s = Scope::read(self.store().distributed())?;
        let (_, proof) = match s.resolve_change(self, peer, intent) {
            Err(e)
                if matches!(intent.change, Change::Live { .. })
                    && matches!(e.code(), "agent_purged" | "unsupported_operation") =>
            {
                return Ok(Reply::LiveRefusal {
                    reason: Refusal::from_error(&e),
                });
            }
            Err(e) if matches!(intent.change, Change::Spawn { .. }) => {
                let selector = match &e {
                    Error::Input { input, .. } => match input.field() {
                        "/project" => Selector::Project,
                        "/role" => Selector::Role,
                        "/sandbox" => Selector::Sandbox,
                        _ => return Err(e),
                    },
                    Error::ConfigInvalid { .. } => Selector::DefaultSandbox,
                    _ => return Err(e),
                };
                return Ok(Reply::SelectorRefused { selector });
            }
            other => other?,
        };
        s.db.execute("DELETE FROM dh_permits WHERE expires<=unixepoch()", [])
            .runtime()?;
        let nonce = Uuid::new_v4().to_string();
        if s.db.execute("INSERT INTO dh_permits(nonce,peer,digest,proof,expires)
            SELECT ?1,?2,?3,?4,unixepoch()+30 WHERE (SELECT count(*) FROM dh_permits WHERE peer=?2)<32",
            params![nonce,peer,fingerprint,proof]).runtime()?!=1{return Err(busy());}
        Ok(Reply::Prepared { nonce })
    }
    pub(super) fn prepare_dispatch(
        &self,
        peer: i64,
        token: &Token,
        intent: Intent,
    ) -> Result<(Caller, RequestEnvelope)> {
        let s = Scope::read(self.store().distributed())?;
        let args = s.permit(self, peer, token, &intent)?;
        let name = intent.agent.as_ref().map_or_else(
            || {
                if matches!(intent.change, Change::Live { .. } | Change::Spawn { .. }) {
                    format!("external:{}.{peer}", s.network)
                } else {
                    format!("operator:{}.{peer}", s.network)
                }
            },
            ToString::to_string,
        );
        Ok((
            Caller::Peer(Arc::new(Principal {
                name,
                peer,
                token: token.clone(),
                intent,
            })),
            args,
        ))
    }
    pub(in crate::runtime) fn commit_remote(
        &mut self,
        p: &Principal,
        caller: &Caller,
        args: &RequestEnvelope,
        facts: &Facts,
    ) -> Result<Response> {
        self.atomic(|core| {
            let checked = Scope::read(core.store().distributed())?
                .permit(core, p.peer, &p.token, &p.intent)?;
            if args.fingerprint() != checked.fingerprint() {
                return Err(denied());
            }
            // The whitelist above is the sole entry into these local mutations.
            // No human socket policy, local request ledger or peer-provided
            // workspace participates in the authorization.
            let reply = core
                .mutate(caller, &p.token.id.to_string(), args, facts)?
                .into_value();
            let s = Scope::read(core.store().distributed())?;
            let qualified = |key: &str, kind: &str| -> Result<Id> {
                s.qualified(reply[key].as_str().ok_or_else(invalid)?, kind)?
                    .parse()
            };
            if matches!(p.intent.change,Change::Live{..}|Change::Spawn{..}) {
                let message=reply["message_id"].as_str().ok_or_else(invalid)?;
                let serial=qualified("message_id","m")?.serial;
                let recipient=reply["agent_id"].as_str().or_else(||reply["recipient"].as_str()).ok_or_else(invalid)?;
                if !s.receive_capacity(p.peer,false)? || !s.inbox_room(p.peer,recipient,false)?{
                    return Err(Refusal::MailboxFull.error());
                }
                let external=p.intent.agent.is_none();
                s.db.execute("INSERT INTO dh_inbound(message,peer,issuer,serial,recipient,external,operation) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                    params![message,p.peer,s.slot,serial,recipient,external,p.token.id.to_string()]).runtime()?;
                if !p.intent.files.is_empty(){
                    s.save_transfer(message,p.peer,&p.intent.files,None).map_err(|e|if e.code()=="daemon_busy"{
                        Refusal::AttachmentLimit.error().with_source(e)
                    }else{e})?;
                }
                if external {core.store().track_call(message)?;}
                if let Change::Spawn{collection:Some(scope),..}=p.intent.change{
                    s.db.execute("UPDATE dh_inbound SET collection=1 WHERE message=?1",[message]).runtime()?;
                    s.retain(core,&p.token.id,message,scope==Collection::Task)?;
                }
            }
            let decision = match &p.intent.change {
                Change::Live{target,mode,..}=>Decision::Sent{recipient:target.clone(),mode:*mode,message_id:qualified("message_id","m")?},
                Change::Spawn { project, .. } => {
                    let worker = core
                        .store()
                        .agent(reply["agent_id"].as_str().ok_or_else(invalid)?)?;
                    let binding = core
                        .config()
                        .distributed
                        .projects
                        .get(project)
                        .ok_or_else(denied)?;
                    if worker.cwd != binding.cwd {
                        return Err(denied());
                    }
                    let agent_id = qualified("agent_id", "a")?;
                    Decision::Spawned {
                        agent_id,
                        message_id: qualified("message_id", "m")?,
                    }
                }
                Change::Control { target, action } => Decision::Control {
                    agent_id: target.clone(),
                    action: *action,
                },
                Change::Respond { .. } => Decision::Answered {
                    approval_id: qualified("approval_id", "p")?,
                    recipient: qualified("recipient", "a")?,
                    message_id: reply["message_id"]
                        .as_str()
                        .map(|_| qualified("message_id", "m"))
                        .transpose()?,
                },
            };
            s.record_decision(&p.token, &decision)?;
            Ok(Response::Recorded(Value::Null))
        })
    }
}
