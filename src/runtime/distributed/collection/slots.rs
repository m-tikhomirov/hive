use super::*;
use crate::federation::operations::Refusal;

#[derive(Clone)]
pub(in crate::runtime::distributed) struct BatchSlot {
    pub sender: String,
    pub batch: String,
    pub position: i64,
    pub join: Option<String>,
    pub member: Option<i64>,
}
impl BatchSlot {
    pub(in crate::runtime::distributed) fn record_token(
        &self,
        db: &Connection,
        key: &Id,
    ) -> Result<()> {
        let changed = db
            .execute(
                "UPDATE dh_slots SET operation=?4,intent=NULL WHERE sender=?1 AND batch=?2 AND position=?3
            AND result IS NULL AND operation IS NULL",
                params![self.sender, self.batch, self.position, key.to_string()],
            )
            .runtime()?;
        if changed != 1 {
            return Err(denied());
        }
        Ok(())
    }
}

impl Core {
    pub(in crate::runtime) fn recover_slots(&mut self) -> Result<()> {
        if self.store().installation.is_none() {
            return Ok(());
        }
        let (not_started, unconfirmed) = self.atomic(|core|{
            let db=core.store().distributed();
            let skipped=db.execute("UPDATE dh_slots SET intent=NULL,result=json_object('error',json_object('code','not_started'))
                WHERE operation IS NULL AND result IS NULL",[]).runtime()?;
            let pending=db.execute("UPDATE dh_operations SET recovering=1 WHERE response IS NULL AND recovery IS NOT NULL",[]).runtime()?;
            Ok((skipped,pending))
        })?;
        if not_started != 0 {
            tracing::info!(name:"recovery.remote_not_started", count=not_started);
        }
        if unconfirmed != 0 {
            tracing::info!(name:"recovery.remote_unconfirmed", count=unconfirmed);
        }
        Ok(())
    }
}
impl Scope<'_> {
    // A finalized decision and its slot are bound by the same origin transaction.
    pub(in crate::runtime::distributed) fn bind_operation(
        &self,
        core: &Core,
        op: &Id,
        peer: i64,
        view: &Value,
    ) -> Result<()> {
        let key = op.to_string();
        let Some((sender, standalone)) = self
            .db
            .query_row(
                "SELECT sender,standalone FROM dh_operations WHERE id=?1 AND recovery IS NOT NULL",
                [&key],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
            )
            .optional()
            .runtime()?
        else {
            return Ok(());
        };
        let result = if let Some(reason) = view.get("refused") {
            let reason: Refusal =
                serde_json::from_value(reason.clone()).map_err(|e| invalid().with_source(e))?;
            json!({"error":{"code":reason.clone().error().code(),"reason":reason}})
        } else {
            view.clone()
        };
        let slot=self.db.query_row("UPDATE dh_slots SET result=?2 WHERE operation=?1 AND result IS NULL RETURNING join_id,member",
            params![key,result.to_string()],|r|Ok((r.get::<_,Option<String>>(0)?,r.get::<_,Option<i64>>(1)?))).optional().runtime()?;
        if !view["message_id"].is_string() || !view["agent_id"].is_string() {
            return Ok(());
        }
        let message = view["message_id"].as_str().ok_or_else(invalid)?;
        let target = view["agent_id"].as_str().ok_or_else(invalid)?;
        let (join, position) = if standalone {
            if sender != "human"
                && core
                    .store()
                    .agent_or_purged(&sender)?
                    .is_none_or(|a| a.terminal())
            {
                return self.close_unbound(&key, peer);
            }
            let join = core.store().create_join(&sender, &key, None)?;
            self.db.execute("INSERT INTO join_members(join_id,requester,position,message_id,target,task_scoped,outcome)
                VALUES(?1,?2,0,?3,?4,1,'pending')",params![join,sender,message,target]).runtime()?;
            self.db
                .execute(
                    "UPDATE dh_operations SET collection_join=?1 WHERE id=?2",
                    params![join, key],
                )
                .runtime()?;
            core.store().join_requested(&join, &sender, &key, 1)?;
            (join, 0)
        } else if let Some((Some(join), Some(position))) = slot {
            if self.db.execute("UPDATE join_members SET message_id=?3,target=?4 WHERE join_id=?1 AND position=?2
                AND outcome='pending' AND EXISTS(SELECT 1 FROM joins WHERE id=?1 AND state IN ('collecting','deadline_passed'))",
                params![join,position,message,target]).runtime()?!=1{
                return self.close_unbound(&key,peer);
            }
            (join, position)
        } else {
            return Ok(());
        };
        self.collect_key(&key, peer, &join, position)
    }
    fn close_unbound(&self, key: &str, peer: i64) -> Result<()> {
        self.db.execute("INSERT INTO dh_collect(key,peer,join_id,position,phase) VALUES(?1,?2,?1,0,'close')",
            params![key,peer]).runtime()?;
        Ok(())
    }
    pub(in crate::runtime::distributed) fn collect_key(
        &self,
        key: &str,
        peer: i64,
        join: &str,
        position: i64,
    ) -> Result<()> {
        self.db.execute("INSERT INTO dh_collect(key,peer,join_id,position,phase) VALUES(?1,?2,?3,?4,'collect')",
            params![key,peer,join,position]).runtime()?;
        Ok(())
    }

    pub(in crate::runtime::distributed) fn task_join(&self, agent: &str) -> Result<Value> {
        let id = self.requested(agent, Kind::Agent, "/target")?;
        let join: Option<String> = self
            .db
            .query_row(
                "SELECT collection_join FROM dh_operations WHERE peer=?1 AND recipient=?2
            AND sender='human' AND collection_join IS NOT NULL",
                params![id.issuer, id.serial],
                |r| r.get(0),
            )
            .optional()
            .runtime()?;
        Ok(json!({"join_id":join.map(|id|self.qualified(&id,"j")).transpose()?}))
    }
}
