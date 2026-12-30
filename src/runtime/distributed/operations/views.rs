//! Positive field projections. A history grant never authorizes native
//! events, prompts, tool arguments, workspace paths or attached files.
use super::*;
impl Scope<'_> {
    pub(super) fn project_view(
        &self,
        q: &Queries,
        policy: &Policy,
        peer: i64,
        op: Operation,
    ) -> Result<Reply> {
        let value = match op {
            Operation::Status { target } => {
                let agent = self.target(q, peer, &target)?;
                self.allowed(policy, peer, &agent, Permission::Status)?;
                let alias: String = self
                    .db
                    .query_row(
                        "SELECT alias FROM dh_peers WHERE slot=?1",
                        [self.slot],
                        |r| r.get(0),
                    )
                    .runtime()?;
                json!({"remote":true,"agent":{"id":target,"remote":true,"node":alias,"online":true,"stale":false,
                    "name":agent.name,"role":agent.role,"state":agent.state,"paused":agent.paused,"ended":agent.terminal(),"sandbox":agent.sandbox}})
            }
            Operation::History {
                target,
                after,
                limit,
            } => {
                let agent = self.target(q, peer, &target)?;
                self.allowed(policy, peer, &agent, Permission::History)?;
                let output = self
                    .allowed(policy, peer, &agent, Permission::Output)
                    .is_ok();
                let page = crate::api::value(q.events(
                    agent.id.as_str(),
                    u64::try_from(after).map_err(|e| invalid().with_source(e))?,
                    u64::try_from(limit).map_err(|e| invalid().with_source(e))?,
                )?);
                self.history_page(&target, &agent, &page, output, false)?
            }
            Operation::Attach {
                target,
                after,
                before,
                limit,
            } => {
                if !(1..=200).contains(&limit)
                    || before == Some(0)
                    || before.is_some() && after.is_some()
                {
                    return Err(denied());
                }
                let agent = self.target(q, peer, &target)?;
                self.allowed(policy, peer, &agent, Permission::History)?;
                self.allowed(policy, peer, &agent, Permission::Status)?;
                let page = match (before, after) {
                    (Some(before), _) => {
                        crate::api::value(q.events_before(&agent.id, before, limit)?)
                    }
                    (None, Some(after)) => crate::api::value(q.events(&agent.id, after, limit)?),
                    (None, None) => crate::api::value(q.events(
                        &agent.id,
                        q.tail_after(&agent.id, limit)?,
                        limit,
                    )?),
                };
                let output = self
                    .allowed(policy, peer, &agent, Permission::Output)
                    .is_ok();
                let events = self.history_page(&target, &agent, &page, output, before.is_some())?;
                let approval = if self
                    .allowed(policy, peer, &agent, Permission::Approvals)
                    .is_ok()
                {
                    self.db.query_row(
                        "SELECT p.serial FROM approvals a JOIN dh_ids p ON p.local=a.id AND p.kind='p' AND p.issuer=?1
                         WHERE a.agent=?2 AND a.state='pending'",params![self.slot,agent.id],|r|r.get::<_,i64>(0)
                    ).optional().runtime()?.map(|serial|self.id(self.slot,Kind::Approval,serial))
                } else {
                    None
                };
                let alias: String = self
                    .db
                    .query_row(
                        "SELECT alias FROM dh_peers WHERE slot=?1",
                        [self.slot],
                        |r| r.get(0),
                    )
                    .runtime()?;
                json!({"live":{"remote":true,"agent_id":target},"events":events,
                    "agent":{"id":target,"name":agent.name,"node":alias,"online":true,"remote":true,
                        "role":agent.role,"sandbox":agent.sandbox,"state":agent.state,"task_outcome":agent.task_outcome,
                        "ended_at":agent.ended_at,"approval_id":approval}})
            }
            Operation::Output { id, offset, limit } => {
                self.verify(&id, self.slot, Kind::Artifact)?;
                let local = self.local(&id.to_string(), "f")?;
                let owner: String = self
                    .db
                    .query_row(
                        "SELECT agent FROM dh_history_outputs WHERE artifact=?1",
                        [&local],
                        |r| r.get(0),
                    )
                    .optional()
                    .runtime()?
                    .ok_or_else(denied)?;
                let agent = self.target(q, peer, &self.qualified(&owner, "a")?.parse()?)?;
                self.allowed(policy, peer, &agent, Permission::History)?;
                self.allowed(policy, peer, &agent, Permission::Output)?;
                let mut output = q.output(
                    &local,
                    offset,
                    usize::try_from(api::pagination::bytes(limit)?)
                        .map_err(|e| invalid().with_source(e))?,
                )?;
                output.artifact_id = id.to_string();
                crate::api::value(output)
            }
            Operation::Approvals {
                target,
                all,
                limit,
                after,
            } => {
                let agent = self.target(q, peer, &target)?;
                self.allowed(policy, peer, &agent, Permission::Approvals)?;
                let after = if let Some((created_at, id)) = after {
                    self.verify(&id, self.slot, Kind::Approval)?;
                    let local = self.local(&id.to_string(), "p")?;
                    if q.approval(&local)?.agent_id != agent.id {
                        return Err(denied());
                    }
                    api::Input::Valid(api::ApprovalCursor {
                        created_at: u64::try_from(created_at)
                            .map_err(|e| invalid().with_source(e))?,
                        id: local,
                    })
                } else {
                    api::Input::Missing
                };
                let exported_id = |local: &str| -> Result<String> {
                    let id: Id = self.qualified(local, "p")?.parse()?;
                    self.verify(&id, self.slot, Kind::Approval)?;
                    Ok(id.to_string())
                };
                let mut page = q.exported_approvals(&api::ApprovalsArgs {
                    agent: agent.id.into(),
                    after,
                    all: all.into(),
                    limit: u64::try_from(limit)
                        .map_err(|e| invalid().with_source(e))?
                        .into(),
                })?;
                for row in &mut page.approvals {
                    row.id = exported_id(&row.id)?;
                    row.agent_id = target.to_string();
                }
                if let Some(cursor) = &mut page.next_after {
                    cursor.id = exported_id(&cursor.id)?;
                }
                crate::api::value(page)
            }
            Operation::Approval { id } => {
                self.verify(&id, self.slot, Kind::Approval)?;
                let a = q.approval(&self.local(&id.to_string(), "p")?)?;
                let target = self.qualified(&a.agent_id, "a")?.parse()?;
                let agent = self.target(q, peer, &target)?;
                self.allowed(policy, peer, &agent, Permission::Approvals)?;
                json!({"approval":{"id":id,"agent_id":target,"state":a.state,"title":a.title,"message":a.message,"schema":a.schema,"destructive":a.destructive,"native":a.native_permission.is_some(),"action":a.action,"created_at":a.created_at}})
            }
            _ => return Err(denied()),
        };
        if api::encoded_len(&value) > 1024 * 1024 {
            return Err(denied());
        }
        Ok(Reply::View { value })
    }
}

impl Scope<'_> {
    // Only pending IDs travel in discovery, and only to the operator
    // authorized to view them. The detail and answer paths recheck rights.
    pub(in crate::runtime) fn attention(
        &self,
        core: &Core,
        peer: i64,
        rows: &mut crate::federation::directory::Projection,
    ) -> Result<()> {
        if !self.operator(peer)? || rows.is_empty() {
            return Ok(());
        }
        let mut stmt = self
            .db
            .prepare_cached(
                "SELECT a.agent,b.serial,p.serial FROM approvals a
             JOIN dh_exports x ON x.agent=a.agent AND x.audience=?1
             JOIN dh_ids b ON b.local=a.agent AND b.kind='a'
             JOIN dh_ids p ON p.local=a.id AND p.kind='p'
             WHERE a.state='pending' AND b.issuer=?2 AND p.issuer=?2",
            )
            .runtime()?;
        let pending = stmt
            .query_map(params![peer, self.slot], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
            .runtime()?;
        for item in pending {
            let (agent, serial, approval) = item.runtime()?;
            if let Some(row) = rows.get_mut(&serial) {
                let agent = core.store().agent(&agent)?;
                match self.allowed(
                    &core.config().distributed,
                    peer,
                    &agent,
                    Permission::Approvals,
                ) {
                    Ok(()) => row.approval = Some(self.id(self.slot, Kind::Approval, approval)),
                    Err(e) if e.code() == "invalid_request" => {}
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(())
    }
}

impl Scope<'_> {
    fn history_page(
        &self,
        target: &Id,
        agent: &Agent,
        page: &Value,
        output: bool,
        backward: bool,
    ) -> Result<Value> {
        let mut rows = Vec::new();
        for event in page["events"].as_array().ok_or_else(invalid)? {
            let kind = event["type"].as_str().ok_or_else(invalid)?;
            let mut data = json!({});
            if kind == "assistant_message" {
                if let Some(text)=event["data"]["text"].as_str() && self.db.query_row(
                            "SELECT EXISTS(SELECT 1 FROM dh_history_outputs WHERE agent=?1 AND event=?2 AND artifact IS NULL)",
                            params![agent.id,event["seq"].as_i64()],|r|r.get::<_,bool>(0)).runtime()? {
                            data=json!({"text":text});
                        }
                        else if output && let Some((artifact,bytes))=self.db.query_row("SELECT h.artifact,a.bytes FROM dh_history_outputs h JOIN artifacts a ON a.id=h.artifact
                            WHERE h.agent=?1 AND h.event=?2",params![agent.id,event["seq"].as_i64()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?))).optional().runtime()? {
                            data=json!({"artifact":{"id":self.qualified(&artifact,"f")?,"bytes":bytes}});
                        }
            }
            if kind == "turn_finished"
                && let Some(status) = event["data"]["status"]
                    .as_str()
                    .filter(|s| matches!(*s, "completed" | "failed" | "interrupted" | "uncertain"))
            {
                data = json!({"status":status});
            }
            rows.push(json!({"agent_id":target,"seq":event["seq"],"timestamp":event["timestamp"],"execution_id":null,"type":kind,"data":data}));
        }

        let mut view = json!({"events":rows,"pruned_through":page["pruned_through"],"history_expired":page["history_expired"]});
        let key = if backward { "older" } else { "cursor" };
        view[key] = page[key].clone();
        Ok(view)
    }
}
