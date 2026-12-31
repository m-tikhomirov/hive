use super::*;

struct Item<'a> {
    operation: &'a api::BatchOperation,
    slot: BatchSlot,
    dest: &'a Destination,
    attempt: &'a str,
}
impl Core {
    pub(in crate::runtime) fn mesh_accept(
        &mut self,
        caller: &Caller,
        id: &str,
        env: &RequestEnvelope,
        facts: &Facts,
    ) -> Result<Value> {
        let Request::Batch(args) = &env.request else {
            return Err(invalid());
        };
        let plan = env.mesh_batch.as_ref().ok_or_else(invalid)?;
        if let Some(join) = args.close_join.as_str() {
            self.store().close_join(join, caller.name())?;
            return Ok(json!({"results":[{"join_id":join,"collection_closed":true}]}));
        }
        let operations = env.checked_batch_items()?;
        let mut keys = HashSet::from([id.to_owned()]);
        let join = self.batch_join(caller, id, args)?;
        let mut results = vec![];
        let mut members = vec![];
        for (i, op) in operations.iter().enumerate() {
            let operation = op.operation_for(env).map_err(|e| at_index(e, i))?;
            if !keys.insert(operation.id.clone())
                || self.store().request_used(caller.name(), &operation.id)?
            {
                return Err(at_index(conflict(), i));
            }
            let collects =
                join.is_some() && !matches!(operation.request.request, Request::Terminate(_));
            let item = Item {
                operation: &operation,
                slot: BatchSlot {
                    sender: caller.name().into(),
                    batch: id.into(),
                    position: indexed(i)?,
                    join: join.clone().filter(|_| collects),
                    member: collects.then(|| indexed(members.len())).transpose()?,
                },
                dest: plan.destinations.get(i).ok_or_else(invalid)?,
                attempt: &plan.attempt,
            };
            let (value, message) = match self.atomic(|core| item.accept(core, caller, facts)) {
                Ok(result) => result,
                Err(e)
                    if plan.independent
                        && !matches!(
                            e.code(),
                            "database_error" | "internal_error" | "state_io"
                        ) =>
                {
                    item.refuse(self, &e)?
                }
                Err(e) => return Err(at_index(e, i)),
            };
            if collects {
                members.push(message.ok_or_else(invalid)?);
            }
            results.push(value);
        }
        if !plan.independent {
            facts.attachments_published()?;
        }
        let mut value = json!({"results":results});
        if let Some(join) = join {
            if members.is_empty() {
                return Err(error(
                    Code::ConflictingArguments,
                    "/operations",
                    "a joined batch with at least one spawn or send operation",
                ));
            }
            self.store()
                .join_requested(&join, caller.name(), id, members.len())?;
            value["join"] = json!({"join_id":join,"members":members});
        }
        Ok(value)
    }
}
impl Item<'_> {
    fn remember(&self, core: &Core, value: &Value) -> Result<()> {
        core.store().remember_protocol(
            &self.slot.sender,
            &self.operation.id,
            &format!("dh-batch/1:{}:{}", self.slot.batch, self.slot.position),
            value,
            3,
        )
    }
    fn attach(&self, core: &Core, message: &str, target: &str, reason: Option<&str>) -> Result<()> {
        if let (Some(join), Some(pos)) = (&self.slot.join, self.slot.member) {
            let task = matches!(&self.operation.request.request,Request::Spawn(a) if a.one_shot().unwrap_or(false));
            core.store().distributed().execute("INSERT INTO join_members(join_id,requester,position,message_id,target,task_scoped,outcome,reason)
                VALUES(?1,?2,?3,?4,?5,?6,CASE WHEN ?7 IS NULL THEN 'pending' ELSE 'undeliverable' END,?7)",
                params![join,self.slot.sender,pos,message,target,task,reason]).runtime()?;
        }
        Ok(())
    }
    fn placeholder(&self) -> String {
        format!("slot:{}.{}", self.attempt, self.slot.position)
    }
    fn refuse(&self, core: &Core, error: &Error) -> Result<(Value, Option<String>)> {
        let value = json!({"error":error});
        let reason = error.code();
        let key = self.placeholder();
        let raw = self.operation.request.clone().into_raw();
        let target = raw["target"]
            .as_str()
            .or(raw["node"].as_str())
            .unwrap_or("unassigned");
        self.attach(core, &key, target, Some(reason))?;
        self.remember(core, &value)?;
        Ok((value, Some(key)))
    }
    fn accept(
        &self,
        core: &mut Core,
        caller: &Caller,
        facts: &Facts,
    ) -> Result<(Value, Option<String>)> {
        let op = self.operation;
        op.request.request.caller_policy(caller)?;
        match self.dest {
            Destination::Local => {
                if core.store().installation.is_some()
                    && matches!(op.request.request, Request::Spawn(_))
                    && core
                        .store()
                        .distributed()
                        .query_row("SELECT operator FROM dh_node WHERE id=1", [], |r| {
                            r.get::<_, bool>(0)
                        })
                        .runtime()?
                {
                    return Err(denied());
                }
                let result = core.dispatch(caller, &op.id, &op.request, facts)?;
                let message = result.message_id().map(str::to_owned);
                if let (Some(join), Some(pos)) = (&self.slot.join, self.slot.member) {
                    let task_scoped =
                        matches!(&op.request.request,Request::Spawn(a) if a.one_shot()?);
                    core.store().join_member(
                        join,
                        caller.name(),
                        MemberInput {
                            message: message.as_deref().ok_or_else(invalid)?,
                            position: index(pos)?,
                            task_scoped,
                        },
                    )?;
                }
                Ok((result.into_value(), message))
            }
            Destination::Letter(to, parcel) => self.letter(core, to, parcel.clone()),
            Destination::Live(files) => self.reserve(core, caller, files),
            Destination::Refused(reason) => self.refuse(core, reason),
        }
    }
    fn letter(
        &self,
        core: &Core,
        to: &Id,
        parcel: Option<Parcel>,
    ) -> Result<(Value, Option<String>)> {
        let env = &self.operation.request;
        env.remote_fields(
            Op::Send,
            &["target", "mode", "body", "attachments", "delay_seconds"],
        )?;
        env.remote_enum(Op::Send, "mode", "the string next-turn")?;
        let Request::Send(a) = &env.request else {
            return Err(invalid());
        };
        let body = a.body.required(Op::Send, "/body")?;
        let at = crate::runtime::scheduled::delay(a)?
            .map(|n| crate::runtime::scheduled::not_before(crate::state::wall_time(), n))
            .transpose()?
            .map(i64::try_from)
            .transpose()
            .map_err(|e| invalid().with_source(e))?;
        let s = Scope::read(core.store().distributed())?;
        let result = s.store_letter(
            &self.slot.sender,
            to.clone(),
            body.to_owned(),
            (parcel, at, self.slot.member.is_some()),
        )?;
        let key = result["message_id"].as_str().ok_or_else(invalid)?;
        if let (Some(join), Some(pos)) = (&self.slot.join, self.slot.member) {
            let local = s.local(key, "m")?;
            self.attach(core, &local, &to.to_string(), None)?;
            s.collect_key(key, to.issuer, join, pos)?;
        }
        self.remember(core, &result)?;
        Ok((result.clone(), Some(key.into())))
    }
    fn reserve(
        &self,
        core: &Core,
        caller: &Caller,
        files: &[Transfer],
    ) -> Result<(Value, Option<String>)> {
        let slot = &self.slot;
        let (peer, mut intent) = slot.intent(core, caller, self.operation)?;
        files.clone_into(&mut intent.files);
        let encoded = serde_json::to_string(&intent).map_err(|e| invalid().with_source(e))?;
        if encoded.len() > 1024 * 1024 - 1024 {
            return Err(error(
                Code::OutOfRange,
                "/body",
                "a remote operation below 1 MiB encoded",
            ));
        }
        let key = self.placeholder();
        self.attach(core, &key, &format!("node:{peer}"), None)?;
        core.store().distributed().execute("INSERT INTO dh_slots(sender,batch,position,attempt,intent,request_id,peer,join_id,member)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",params![slot.sender,slot.batch,slot.position,self.attempt,encoded,self.operation.id,peer,slot.join,slot.member]).runtime()?;
        let value = json!({"pending":true,"node_slot":peer,"request_id":self.operation.id});
        self.remember(core, &value)?;
        Ok((value, Some(key)))
    }
}
