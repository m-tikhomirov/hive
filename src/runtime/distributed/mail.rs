//! Only the owning daemon writes its mailbox. No network operation runs in
//! a writer job, and the transport sees only committed packets and receipts.
use super::*;
use crate::{
    federation::{directory::agent_id, mail::*},
    runtime::{
        Core,
        core::eligible,
        domain::{AgentState, DeliveryMode, EventKind},
        features,
    },
};
use uuid::Uuid;

impl Scope<'_> {
    pub(super) fn id(&self, issuer: i64, kind: Kind, serial: i64) -> Id {
        Id {
            federation: self.network.clone(),
            issuer,
            kind,
            serial,
        }
    }
    pub(super) fn verify(&self, id: &Id, issuer: i64, kind: Kind) -> Result<()> {
        if id.federation != self.network || id.issuer != issuer || id.kind != kind {
            return Err(denied());
        }
        Ok(())
    }
    fn granted(&self, sender: &str, to: &Id) -> Result<bool> {
        self.db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM dh_directory WHERE owner=?1 AND serial=?2)
            AND (?3='human' OR EXISTS(SELECT 1 FROM dh_exports WHERE agent=?3 AND audience=?1))",
                params![to.issuer, to.serial, sender],
                |r| r.get(0),
            )
            .runtime()
    }
    fn sender(&self, sender: &str) -> Result<Option<Id>> {
        (sender != "human")
            .then(|| agent_id(self.db, sender))
            .transpose()
    }
    fn room(&self, peer: i64) -> Result<bool> {
        // At 64 KiB per letter the queued text is bounded to 16 MiB per
        // peer and 128 MiB overall. Settled bodies are discarded on ACK.
        self.db.query_row("SELECT (SELECT count(*) FROM dh_outbox WHERE peer=?1 AND state='queued_remote')<256
            AND (SELECT count(*) FROM dh_outbox WHERE state='queued_remote')<2048",[peer],|r|r.get(0)).runtime()
    }
    fn enqueue(&self, sender: &str, to: Id, text: String) -> Result<Value> {
        let peer = to.issuer;
        self.verify(&to, peer, Kind::Agent)?;
        if peer == self.slot || !self.granted(sender, &to)? {
            return Err(denied());
        }
        if !self.room(peer)? {
            return Err(crate::error::Error::daemon_busy(
                "Remote queue is full. Retry with the same request ID.",
            ));
        }
        let seq = self
            .db
            .query_row(
                "UPDATE dh_streams SET sent=sent+1 WHERE peer=?1 AND retired=0 RETURNING sent",
                [peer],
                |r| r.get(0),
            )
            .runtime()?;
        let serial = self
            .db
            .query_row(
                "UPDATE dh_node SET used=used+1 WHERE id=1 RETURNING used",
                [],
                |r| r.get(0),
            )
            .runtime()?;
        let id = self.id(self.slot, Kind::Message, serial);
        let message = Uuid::new_v4().to_string();
        self.db
            .execute(
                "INSERT INTO dh_ids VALUES('m',?1,?2,?3)",
                params![message, self.slot, serial],
            )
            .runtime()?;
        let letter = Letter {
            to,
            from: self.sender(sender)?,
            text,
        };
        let key = Key::new(seq, id, &letter)?;
        self.db
            .execute(
                "INSERT INTO dh_outbox(message,peer,seq,sender,recipient,body,digest)
             VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![
                    message,
                    peer,
                    seq,
                    sender,
                    letter.to.serial,
                    letter.text,
                    key.digest
                ],
            )
            .runtime()?;
        Ok(json!({"message_id":key.id,"delivery_state":"queued_remote","recipient":letter.to}))
    }
    fn head(&self, peer: i64) -> Result<Option<Envelope>> {
        let Some((seq,message,serial,sender,recipient,text,digest,skip))=self.db.query_row(
            "SELECT o.seq,o.message,b.serial,o.sender,o.recipient,o.body,o.digest,o.skip FROM dh_outbox o
             JOIN dh_ids b ON b.local=o.message AND b.kind='m'
             WHERE o.peer=?1 AND o.state='queued_remote' ORDER BY o.seq LIMIT 1",[peer],|r|
                Ok((r.get(0)?,r.get::<_,String>(1)?,r.get(2)?,r.get::<_,String>(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get::<_,bool>(7)?))
        ).optional().runtime()? else {return Ok(None)};
        let key = Key {
            seq,
            id: self.id(self.slot, Kind::Message, serial),
            digest,
        };
        let letter = Letter {
            to: self.id(peer, Kind::Agent, recipient),
            from: self.sender(&sender)?,
            text,
        };
        key.verify(Some(&letter))?;
        let skip = skip || !self.granted(&sender, &letter.to)?;
        self.db
            .execute(
                "UPDATE dh_outbox SET attempted=1,skip=?2 WHERE message=?1",
                params![message, skip],
            )
            .runtime()?;
        Ok(Some(Envelope {
            key,
            letter: (!skip).then_some(letter),
        }))
    }
    fn decide(&self, core: &Core, peer: i64, env: Envelope) -> Result<Receipt> {
        let Envelope { key, letter } = env;
        self.verify(&key.id, peer, Kind::Message)?;
        key.verify(letter.as_ref())?;
        let (received,serial,digest,decision)=self.db.query_row(
            "SELECT received,serial,digest,decision FROM dh_streams WHERE peer=?1 AND retired=0",[peer],
            |r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,Option<String>>(3)?))).optional().runtime()?.ok_or_else(denied)?;
        if key.seq == received && key.id.serial == serial && digest.as_ref() == Some(&key.digest) {
            let decision = match decision.as_deref() {
                Some("accepted") => Decision::Accepted,
                Some("rejected") => Decision::Rejected,
                _ => return Err(invalid()),
            };
            return Ok(Receipt { key, decision });
        }
        if received.checked_add(1) != Some(key.seq) || serial >= key.id.serial {
            return Err(denied());
        }
        let decision = if let Some(letter) = letter {
            self.admit(core, peer, &key.id, letter)?
        } else {
            Decision::Rejected
        };
        let name = match decision {
            Decision::Accepted => "accepted",
            Decision::Rejected => "rejected",
            Decision::Busy => return Ok(Receipt { key, decision }),
        };
        self.db
            .execute(
                "UPDATE dh_streams SET received=?2,serial=?3,digest=?4,decision=?5 WHERE peer=?1",
                params![peer, key.seq, key.id.serial, key.digest, name],
            )
            .runtime()?;
        Ok(Receipt { key, decision })
    }
    fn admit(&self, core: &Core, peer: i64, id: &Id, letter: Letter) -> Result<Decision> {
        self.verify(&letter.to, self.slot, Kind::Agent)?;
        let external = letter.from.is_none();
        let sender = if let Some(from) = letter.from {
            self.verify(&from, peer, Kind::Agent)?;
            from.to_string()
        } else {
            format!("external:{}.{}", self.network, peer)
        };
        let Some(target) = self
            .db
            .query_row(
                "SELECT r.local FROM dh_retained r JOIN dh_exports e ON e.agent=r.local
            WHERE r.issuer=?1 AND r.serial=?2 AND e.audience=?3",
                params![self.slot, letter.to.serial, peer],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .runtime()?
        else {
            return Ok(Decision::Rejected);
        };
        let mut agent = core.store().agent(&target)?;
        if eligible(&agent).is_err() || agent.tool_catalog.number() < 3 {
            return Ok(Decision::Rejected);
        }
        let room=self.db.query_row("SELECT (SELECT count(*) FROM dh_inbound WHERE peer=?1 AND recipient=?2 AND pending=1)<16",
             params![peer,target],|r|r.get::<_,bool>(0)).runtime()?;
        if !room {
            return Ok(Decision::Rejected);
        }
        let capacity=self.db.query_row("SELECT
            (SELECT count(*) FROM dh_inbound WHERE peer=?1 AND pending=1)+(SELECT count(*) FROM dh_outcomes WHERE peer=?1)<256 AND
            (SELECT count(*) FROM dh_inbound WHERE pending=1)+(SELECT count(*) FROM dh_outcomes)<2048",[peer],|r|r.get::<_,bool>(0)).runtime()?;
        if !capacity {
            return Ok(Decision::Busy);
        }
        let message = Uuid::new_v4().to_string();
        self.db.execute("INSERT INTO dh_inbound(message,peer,serial,recipient,external) VALUES(?1,?2,?3,?4,?5)",
            params![message,peer,id.serial,target,external]).runtime()?;
        self.db
            .execute(
                "INSERT INTO dh_ids VALUES('m',?1,?2,?3)",
                params![message, peer, id.serial],
            )
            .runtime()?;
        wake(core, &mut agent)?;
        core.store()
            .enqueue(&message, &sender, &target, &letter.text)?;
        if external {
            core.store().track_call(&message)?;
        }
        core.store().event(
            &agent,
            EventKind::MessageAccepted,
            json!({"id":message,"sender":sender,"body":letter.text,"sender_turn_id":null}),
        )?;
        Ok(Decision::Accepted)
    }
    fn settle(&self, core: &Core, peer: i64, ack: Receipt) -> Result<()> {
        self.verify(&ack.key.id, self.slot, Kind::Message)?;
        if ack.decision == Decision::Busy {
            return Err(invalid());
        }
        let status = if ack.decision == Decision::Accepted {
            "accepted"
        } else {
            "rejected"
        };
        let sender=self.db.query_row("UPDATE dh_outbox SET state=?1,body=NULL WHERE peer=?2 AND seq=?3 AND digest=?4
            AND seq=(SELECT min(seq) FROM dh_outbox WHERE peer=?2 AND state='queued_remote')
            AND attempted=1 AND message=(SELECT local FROM dh_ids WHERE issuer=?5 AND serial=?6 AND kind='m')
            AND (outcome IS NULL OR ?1='accepted') RETURNING sender",
            params![status,peer,ack.key.seq,ack.key.digest,self.slot,ack.key.id.serial],|r|r.get::<_,String>(0)).optional().runtime()?.ok_or_else(denied)?;
        if ack.decision == Decision::Rejected {
            notice(core, &sender, &ack.key.id, status)?;
        }
        Ok(())
    }
    fn failure(&self, core: &Core, peer: i64, outcome: &Outcome) -> Result<()> {
        self.verify(&outcome.id, self.slot, Kind::Message)?;
        let (message,sender,old)=self.db.query_row("SELECT o.message,o.sender,o.outcome FROM dh_outbox o JOIN dh_ids b ON b.local=o.message
            WHERE b.issuer=?1 AND b.serial=?2 AND b.kind='m' AND o.peer=?3 AND o.sender<>'human' AND o.attempted=1 AND o.state IN ('accepted','queued_remote')",
            params![self.slot,outcome.id.serial,peer],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<String>>(2)?))).optional().runtime()?.ok_or_else(denied)?;
        let name = outcome.failure.name();
        if let Some(old) = old {
            return if old == name { Ok(()) } else { Err(denied()) };
        }
        self.db
            .execute(
                "UPDATE dh_outbox SET outcome=?1 WHERE message=?2",
                params![name, message],
            )
            .runtime()?;
        notice(core, &sender, &outcome.id, name)
    }
    fn outcome(&self, peer: i64) -> Result<Option<Outcome>> {
        let Some((serial, name)) = self
            .db
            .query_row(
                "SELECT serial,state FROM dh_outcomes WHERE peer=?1 ORDER BY serial LIMIT 1",
                [peer],
                |r| Ok((r.get(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .runtime()?
        else {
            return Ok(None);
        };
        let failure = match name.as_str() {
            "failed" => Failure::Failed,
            "interrupted" => Failure::Interrupted,
            "undeliverable" => Failure::Undeliverable,
            "uncertain" => Failure::Uncertain,
            _ => return Err(invalid()),
        };
        Ok(Some(Outcome {
            id: self.id(peer, Kind::Message, serial),
            failure,
        }))
    }
}
fn wake(core: &Core, a: &mut crate::runtime::domain::Agent) -> Result<()> {
    if features::available(a) && a.state == AgentState::Stopped && !a.paused {
        a.state = AgentState::Starting;
        core.store().save(a)?;
    }
    Ok(())
}
fn notice(core: &Core, sender: &str, id: &Id, state: &str) -> Result<()> {
    if sender == "human" {
        return Ok(());
    }
    let Some(mut agent) = core.store().agent_or_purged(sender)? else {
        return Ok(());
    };
    if eligible(&agent).is_err() {
        return Ok(());
    }
    wake(core, &mut agent)?;
    let message = Uuid::new_v4().to_string();
    let body = format!("Remote delivery of {id} ended with {state}.");
    core.store().enqueue(&message, "hive", sender, &body)?;
    core.store().event(
        &agent,
        EventKind::MessageAccepted,
        json!({"id":message,"sender":"hive","body":body,"sender_turn_id":null}),
    )
}
impl Shared {
    pub(super) async fn queue_letter(
        &self,
        caller: Caller,
        id: String,
        request: RequestEnvelope,
        to: Id,
    ) -> Result<Route> {
        self.with(move |core| {
            caller.check(core)?;
            if caller.is_system() {
                return Err(denied());
            }
            if let Some(agent) = caller.agent_id()
                && core.store().agent_catalog(agent)?.number() < 3
            {
                return Err(denied());
            }
            request.request.caller_policy(&caller)?;
            use sha2::Digest as _;
            let fingerprint = format!(
                "dh-send/1:{:x}",
                sha2::Sha256::digest(request.fingerprint())
            );
            if let Some(old) = core
                .store()
                .prior_protocol(caller.name(), &id, &fingerprint, 3)?
            {
                return Ok(Route::Reply(old));
            }
            let Request::Send(args) = &request.request else {
                return Err(invalid());
            };
            if !matches!(args.delivery_mode()?, None | Some(DeliveryMode::NextTurn))
                || !args.delay_seconds.is_missing()
                || (!args.attachments.is_missing()
                    && !args.attachments.get().is_some_and(Vec::is_empty))
            {
                return Err(invalid());
            }
            let text = args.body.required(Op::Send, "/body")?.to_owned();
            core.atomic(|core| {
                if let Some(agent) = caller.agent_id() {
                    eligible(&core.store().agent(agent)?)?;
                }
                let scope = Scope::read(core.store().distributed())?;
                let result = scope.enqueue(caller.name(), to, text)?;
                core.store()
                    .remember_protocol(caller.name(), &id, &fingerprint, &result, 3)?;
                Ok(Route::Reply(result))
            })
        })
        .await
    }
    pub(crate) async fn next_mail(
        &self,
        peer: i64,
        send: bool,
        report: bool,
    ) -> Result<(Option<Envelope>, Option<Outcome>)> {
        if !send && !report {
            return Ok((None, None));
        }
        let (queued,outcome)=self.peer_reader()?.directory(move|q|{
            let scope=Scope::read(q.distributed())?;
            let queued=send && scope.db.query_row("SELECT EXISTS(SELECT 1 FROM dh_outbox WHERE peer=?1 AND state='queued_remote')",[peer],|r|r.get::<_,bool>(0)).runtime()?;
            Ok((queued,if report {scope.outcome(peer)?}else{None}))
        }).await?;
        let envelope = if queued {
            self.with(move |core| {
                core.atomic(|core| Scope::read(core.store().distributed())?.head(peer))
            })
            .await?
        } else {
            None
        };
        Ok((envelope, outcome))
    }
    pub(crate) async fn accept_mail(&self, peer: i64, env: Envelope) -> Result<Receipt> {
        self.with(move |core| {
            core.atomic(|core| Scope::read(core.store().distributed())?.decide(core, peer, env))
        })
        .await
    }
    pub(crate) async fn settle_mail(&self, peer: i64, ack: Receipt) -> Result<()> {
        self.with(move |core| {
            core.atomic(|core| Scope::read(core.store().distributed())?.settle(core, peer, ack))
        })
        .await
    }
    pub(crate) async fn accept_outcome(&self, peer: i64, o: Outcome) -> Result<Outcome> {
        self.with(move |core| {
            core.atomic(|core| {
                Scope::read(core.store().distributed())?.failure(core, peer, &o)?;
                Ok(o)
            })
        })
        .await
    }
    pub(crate) async fn confirm_outcome(&self, peer: i64, o: Outcome) -> Result<()> {
        self.with(move |core| {
            core.atomic(|core| {
                if core
                    .store()
                    .distributed()
                    .execute(
                        "DELETE FROM dh_outcomes WHERE peer=?1 AND serial=?2 AND state=?3",
                        params![peer, o.id.serial, o.failure.name()],
                    )
                    .runtime()?
                    != 1
                {
                    return Err(denied());
                }
                Ok(())
            })
        })
        .await
    }
}

impl Core {
    pub(in crate::runtime) fn retirement_notices(&mut self) -> Result<()> {
        if self.store().installation.is_none() {
            return Ok(());
        }
        self.atomic(|core|{
            let scope=Scope::read(core.store().distributed())?;
            scope.db.execute("DELETE FROM dh_permits",[]).runtime()?;
            let mut sql=scope.db.prepare("SELECT o.message,b.serial,o.sender,o.state FROM dh_outbox o JOIN dh_ids b ON b.kind='m' AND b.local=o.message
                WHERE o.state IN ('uncertain','undeliverable') AND o.notified=0 AND o.sender<>'human'").runtime()?;
            let records=sql.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?))).runtime()?.collect::<rusqlite::Result<Vec<_>>>().runtime()?;
            for (message,serial,sender,state) in records{
                notice(core,&sender,&scope.id(scope.slot,Kind::Message,serial),&state)?;
                scope.db.execute("UPDATE dh_outbox SET notified=1 WHERE message=?1",[message]).runtime()?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;
