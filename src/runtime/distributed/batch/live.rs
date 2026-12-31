use super::*;

struct Reservation {
    slot: BatchSlot,
    peer: i64,
    intent: Intent,
}
impl Scope<'_> {
    fn reservations(&self, caller: &str, batch: &str, attempt: &str) -> Result<Vec<Reservation>> {
        let mut q=self.db.prepare("SELECT position,peer,join_id,member,intent FROM dh_slots
            WHERE sender=?1 AND batch=?2 AND attempt=?3 AND operation IS NULL AND result IS NULL ORDER BY position").runtime()?;
        let rows = q
            .query_map(params![caller, batch, attempt], |r| {
                Ok((
                    BatchSlot {
                        sender: caller.into(),
                        batch: batch.into(),
                        position: r.get(0)?,
                        join: r.get(2)?,
                        member: r.get(3)?,
                    },
                    r.get(1)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .runtime()?;
        rows.map(|r| {
            let (slot, peer, raw) = r.runtime()?;
            let intent = serde_json::from_str(&raw).map_err(|e| invalid().with_source(e))?;
            Ok(Reservation { slot, peer, intent })
        })
        .collect()
    }
    pub(super) fn decisions(&self, sender: &str, batch: &str, mut value: Value) -> Result<Value> {
        let mut q=self.db.prepare("SELECT position,result,member FROM dh_slots WHERE sender=?1 AND batch=?2 AND result IS NOT NULL").runtime()?;
        let rows = q
            .query_map(params![sender, batch], |r| {
                Ok((
                    r.get(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                ))
            })
            .runtime()?;
        for row in rows {
            let (position, encoded, member) = row.runtime()?;
            let result: Value =
                serde_json::from_str(&encoded).map_err(|e| invalid().with_source(e))?;
            if let Some(member) = member
                && let Some(id) = result["message_id"].as_str()
            {
                *value["join"]["members"]
                    .get_mut(index(member)?)
                    .ok_or_else(invalid)? = json!(id);
            }
            *value["results"]
                .get_mut(index(position)?)
                .ok_or_else(invalid)? = result;
        }
        self.output(&mut value, "")?;
        Ok(value)
    }
}

impl Shared {
    pub(super) async fn issue_reserved(
        &self,
        caller: &Caller,
        batch: &str,
        attempt: &str,
        env: &RequestEnvelope,
    ) -> Result<()> {
        let sender = caller.name().to_owned();
        let key = batch.to_owned();
        let token = attempt.to_owned();
        let reservations = self
            .with(move |core| {
                Scope::read(core.store().distributed())?.reservations(&sender, &key, &token)
            })
            .await?;
        let mut jobs = tokio::task::JoinSet::new();
        let mut first_error = None;
        for reservation in reservations {
            let op = env
                .checked_batch_items()?
                .get(index(reservation.slot.position)?)
                .ok_or_else(invalid)?
                .operation_for(env)?;
            let hub = self.clone();
            let caller = caller.clone();
            jobs.spawn(async move { hub.run_reserved(reservation, caller, op).await });
            if jobs.len() >= 4 {
                collect_next(&mut jobs, &mut first_error).await;
            }
        }
        while !jobs.is_empty() {
            collect_next(&mut jobs, &mut first_error).await;
        }
        first_error.map_or(Ok(()), Err)
    }
    async fn run_reserved(
        &self,
        reservation: Reservation,
        caller: Caller,
        op: api::BatchOperation,
    ) -> Result<()> {
        let Reservation { slot, peer, intent } = reservation;
        if let Err(e) = slot.clone().issue(self, caller, op, (peer, intent)).await {
            // Once there is a token only the owner's decision (or retirement)
            // can settle this slot. The collection pump reconciles lost replies.
            let refusal = if e.code()=="daemon_unavailable" {
                json!({"error":{"code":"not_started","message":"The peer was unavailable before dispatch."}})
            } else {json!({"error":e})}.to_string();
            let saved = self.with(move|core|core.atomic(|core|{
                core.store().distributed().execute("UPDATE dh_slots SET result=?4,intent=NULL
                    WHERE sender=?1 AND batch=?2 AND position=?3 AND operation IS NULL AND result IS NULL",
                    params![slot.sender,slot.batch,slot.position,refusal]).runtime()
            })).await;
            let decision = match saved {
                Ok(1) => "not_issued",
                Ok(_) => "check_receipt",
                Err(_) => "save_failed",
            };
            if super::infrastructure(&e) || saved.is_err() {
                tracing::warn!(name:"federation.batch_issue_failed",peer_slot=peer,code=e.code(),error=&e as &(dyn std::error::Error+'static),decision=decision);
            } else {
                tracing::info!(name:"federation.batch_decision",peer_slot=peer,code=e.code(),decision=decision);
            }
            saved?;
        }
        Ok(())
    }
}
async fn collect_next(jobs: &mut tokio::task::JoinSet<Result<()>>, error: &mut Option<Error>) {
    if let Some(result) = jobs.join_next().await
        && let Err(cause) = result.map_err(|e| invalid().with_source(e)).and_then(|v| v)
    {
        tracing::error!(name:"federation.batch_dispatch_failed",code=cause.code(),error=&cause as &(dyn std::error::Error+'static));
        error.get_or_insert(cause);
    }
}
