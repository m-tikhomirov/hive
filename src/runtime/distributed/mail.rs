//! Only the owning daemon writes its mailbox. No network operation runs in
//! a writer job, and the transport sees only committed packets and receipts.
use super::*;
use crate::federation::Attempts;
use crate::runtime::attachments::Attachment;
use crate::{
    federation::{
        directory::agent_id,
        mail::{
            Decision, Envelope, Failure, Key, Letter, Outcome, Receipt, Transfer, transfer_size,
        },
    },
    runtime::{
        Core,
        core::eligible,
        domain::{AgentState, DeliveryMode, EventKind},
        features,
    },
};
use uuid::Uuid;
mod parcels;
pub(super) use parcels::export_plan;

type Parcel = (String, Vec<Transfer>);

struct Loss {
    phase: &'static str,
    error: crate::error::Error,
}
struct Outbound {
    envelope: Envelope,
    loss: Option<Loss>,
}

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
    #[cfg(test)]
    fn enqueue(&self, sender: &str, to: Id, text: String) -> Result<Value> {
        self.enqueue_message(sender, to, text, (None, None))
    }
    #[cfg(test)]
    fn enqueue_message(
        &self,
        sender: &str,
        to: Id,
        text: String,
        parcel: (Option<Parcel>, Option<i64>),
    ) -> Result<Value> {
        self.store_letter(sender, to, text, (parcel.0, parcel.1, false))
    }
    pub(super) fn store_letter(
        &self,
        sender: &str,
        to: Id,
        text: String,
        (parcel, not_before, collection): (Option<Parcel>, Option<i64>, bool),
    ) -> Result<Value> {
        let peer = to.issuer;
        self.verify(&to, peer, Kind::Agent)?;
        if peer == self.slot || !self.member(peer)? {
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
        let (root, files) = parcel.unzip();
        let letter = Letter {
            collection,
            not_before,
            files: files.unwrap_or_default(),
            to,
            from: self.sender(sender)?,
            text,
        };
        let key = Key::new(seq, id, &letter)?;
        key.verify(Some(&letter))?;
        let has_files = !letter.files.is_empty();
        let check = key.identity_check((&message, sender), &letter.to, &letter.text, has_files)?;
        if let Some(root) = root {
            self.save_transfer(&message, peer, &letter.files, Some(&root))?;
        }
        self.db
            .execute(
                "INSERT INTO dh_outbox(message,peer,seq,sender,recipient,body,digest,has_files,identity_check,not_before,cursor,collection)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
                params![
                    message,
                    peer,
                    seq,
                    sender,
                    letter.to.serial,
                    letter.text,
                    key.digest,
                    has_files,
                    check,not_before,serial,collection
                ],
            )
            .runtime()?;
        Ok({
            let mut value =
                json!({"message_id":key.id,"delivery_state":"queued_remote","recipient":letter.to});
            if let Some(at) = not_before {
                value["not_before"] = json!(at);
            }
            value
        })
    }
    #[cfg(test)]
    fn head(&self, peer: i64) -> Result<Option<Envelope>> {
        self.next_envelope(peer)
            .map(|v| v.map(|item| item.envelope))
    }
    fn next_envelope(&self, peer: i64) -> Result<Option<Outbound>> {
        let Some((seq,message,serial,sender,recipient,text,digest,skip,has_files,check,not_before,collection))=self.db.query_row(
            "SELECT o.seq,o.message,b.serial,o.sender,o.recipient,o.body,o.digest,o.skip,o.has_files,o.identity_check,o.not_before,o.collection FROM dh_outbox o
             JOIN dh_ids b ON b.local=o.message AND b.kind='m'
             WHERE o.peer=?1 AND o.state='queued_remote' ORDER BY o.seq LIMIT 1",[peer],|r|
                Ok((r.get(0)?,r.get::<_,String>(1)?,r.get(2)?,r.get::<_,String>(3)?,r.get(4)?,r.get::<_,String>(5)?,r.get(6)?,r.get::<_,bool>(7)?,r.get::<_,bool>(8)?,r.get::<_,[u8;32]>(9)?,r.get(10)?,r.get(11)?))
        ).optional().runtime()? else {return Ok(None)};
        let key = Key {
            seq,
            id: self.id(self.slot, Kind::Message, serial),
            digest,
        };
        key.verify(None)?;
        let to = self.id(peer, Kind::Agent, recipient);
        if check != key.identity_check((&message, &sender), &to, &text, has_files)? {
            return Err(invalid());
        }
        let mut loss = None;
        let mut letter = None;
        if !skip && self.member(peer)? {
            let from = self.sender(&sender)?;
            let files = if has_files {
                self.outgoing_files(&message, peer)?
            } else {
                Ok(Vec::new())
            };
            match files {
                Ok(files) => {
                    let original = Letter {
                        collection,
                        not_before,
                        to,
                        from,
                        text,
                        files,
                    };
                    match key.verify(Some(&original)) {
                        Ok(()) => letter = Some(original),
                        Err(error) if has_files => {
                            loss = Some(Loss {
                                phase: "digest_mismatch",
                                error,
                            });
                        }
                        Err(e) => return Err(e),
                    }
                }
                Err(reason) => loss = Some(reason),
            }
        }
        // A peer may already have accepted the original bytes. Only its
        // authenticated receipt decides the outcome of a skip.
        let changed = self
            .db
            .execute(
                "UPDATE dh_outbox SET attempted=1,skip=?2 WHERE message=?1",
                params![message, letter.is_none()],
            )
            .runtime()?;
        if changed != 1 {
            return Err(invalid());
        }
        Ok(Some(Outbound {
            envelope: Envelope { key, letter },
            loss,
        }))
    }
    fn previous(&self, peer: i64, env: &Envelope) -> Result<Option<Decision>> {
        let Envelope { key, letter } = env;
        self.verify(&key.id, peer, Kind::Message)?;
        key.verify(letter.as_ref())?;
        let (received,serial,digest,decision)=self.db.query_row(
            "SELECT received,serial,digest,decision FROM dh_streams WHERE peer=?1 AND retired=0",[peer],
            |r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,Option<String>>(3)?))).optional().runtime()?.ok_or_else(denied)?;
        if key.seq == received && key.id.serial == serial && digest.as_ref() == Some(&key.digest) {
            let decision: Decision =
                serde_json::from_value(json!(decision)).map_err(|e| invalid().with_source(e))?;
            if decision == Decision::Busy {
                return Err(invalid());
            }
            return Ok(Some(decision));
        }
        if received.checked_add(1) != Some(key.seq) || serial >= key.id.serial {
            return Err(denied());
        }
        Ok(None)
    }
    fn decide(&self, core: &Core, peer: i64, env: Envelope) -> Result<Receipt> {
        self.deliver(core, peer, env, &[])
    }
    fn deliver(
        &self,
        core: &Core,
        peer: i64,
        env: Envelope,
        files: &[Attachment],
    ) -> Result<Receipt> {
        if let Some(decision) = self.previous(peer, &env)? {
            return Ok(Receipt {
                key: env.key,
                decision,
            });
        }
        let Envelope { key, letter } = env;
        let decision = if let Some(letter) = letter {
            self.admit(core, &key.id, letter, files)?
        } else {
            Decision::Rejected
        };
        if decision == Decision::Busy {
            return Ok(Receipt { key, decision });
        }
        let name = decision.code();
        self.db
            .execute(
                "UPDATE dh_streams SET received=?2,serial=?3,digest=?4,decision=?5 WHERE peer=?1",
                params![peer, key.seq, key.id.serial, key.digest, name],
            )
            .runtime()?;
        Ok(Receipt { key, decision })
    }
    fn recipient(
        &self,
        core: &Core,
        peer: i64,
        to: &Id,
        scheduled: bool,
    ) -> Result<std::result::Result<crate::runtime::domain::Agent, Decision>> {
        self.verify(to, self.slot, Kind::Agent)?;
        let Some(target) = self
            .db
            .query_row(
                "SELECT r.local FROM dh_retained r WHERE r.issuer=?1 AND r.serial=?2
            AND EXISTS(SELECT 1 FROM dh_peers WHERE slot=?3)",
                params![self.slot, to.serial, peer],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .runtime()?
        else {
            return Ok(Err(Decision::RecipientEnded));
        };
        let agent = core.store().agent(&target)?;
        if eligible(&agent).is_err() {
            return Ok(Err(Decision::RecipientEnded));
        }
        if agent.tool_catalog.number() < 3 {
            return Ok(Err(Decision::Unsupported));
        }
        if !self.inbox_room(peer, &target, scheduled)? {
            return Ok(Err(Decision::MailboxFull));
        }
        Ok(Ok(agent))
    }
    pub(super) fn inbox_room(&self, peer: i64, recipient: &str, scheduled: bool) -> Result<bool> {
        self.db
            .query_row(
                "SELECT count(*)<32 AND count(*) FILTER(WHERE (m.state='scheduled' AND m.not_before>unixepoch())=?3)<16
            FROM dh_inbound i JOIN messages m ON m.id=i.message
            WHERE i.peer=?1 AND i.recipient=?2 AND i.pending=1",
                params![peer, recipient, scheduled],
                |r| r.get(0),
            )
            .runtime()
    }
    pub(super) fn receive_capacity(&self, peer: i64, future: bool) -> Result<bool> {
        self.db
            .query_row(
                "WITH charged(peer,future) AS (
            SELECT i.peer,m.state='scheduled' AND m.not_before>unixepoch()
            FROM dh_inbound i JOIN messages m ON m.id=i.message WHERE i.pending=1
            UNION ALL SELECT peer,0 FROM dh_outcomes)
            SELECT count(*) FILTER(WHERE peer=?1 AND future=?2)<256
                AND count(*) FILTER(WHERE future=?2)<2048
                AND count(*) FILTER(WHERE peer=?1)<512 AND count(*)<4096 FROM charged",
                params![peer, future],
                |r| r.get(0),
            )
            .runtime()
    }
    fn admit(
        &self,
        core: &Core,
        id: &Id,
        letter: Letter,
        files: &[Attachment],
    ) -> Result<Decision> {
        let peer = id.issuer;
        self.verify(&letter.to, self.slot, Kind::Agent)?;
        let future = letter.future();
        let external = letter.from.is_none();
        let sender = if let Some(from) = letter.from {
            self.verify(&from, peer, Kind::Agent)?;
            from.to_string()
        } else {
            format!("external:{}.{}", self.network, peer)
        };
        let mut agent = match self.recipient(core, peer, &letter.to, future)? {
            Ok(agent) => agent,
            Err(reason) => return Ok(reason),
        };
        let target = agent.id.clone();
        if files.len() != letter.files.len()
            || !files.is_empty() && !self.capacity(peer, transfer_size(&letter.files)?, false)?
        {
            return Ok(Decision::AttachmentLimit);
        }
        if !self.receive_capacity(peer, future)? {
            return Ok(if future {
                Decision::MailboxFull
            } else {
                Decision::Busy
            });
        }
        let message = Uuid::new_v4().to_string();
        if !files.is_empty() {
            self.save_transfer(&message, peer, &letter.files, None)?;
        }
        self.db.execute("INSERT INTO dh_inbound(message,peer,issuer,serial,recipient,external,collection) VALUES(?1,?2,?2,?3,?4,?5,?6)",
            params![message,peer,id.serial,target,external,letter.collection]).runtime()?;
        self.db
            .execute(
                "INSERT INTO dh_ids VALUES('m',?1,?2,?3)",
                params![message, peer, id.serial],
            )
            .runtime()?;
        if let Some(at) = letter.not_before {
            let at = u64::try_from(at).map_err(|e| invalid().with_source(e))?;
            core.store().enqueue_scheduled(
                crate::runtime::store::Input::new(&message, &sender, &target, &letter.text),
                at,
            )?;
        } else {
            wake(core, &mut agent)?;
            core.store()
                .enqueue(&message, &sender, &target, &letter.text)?;
        }
        core.store().attach(&message, files)?;
        if letter.collection {
            self.retain(core, id, &message, false)?;
        }
        if external {
            core.store().track_call(&message)?;
        }
        core.store().event(&agent, EventKind::MessageAccepted, {
            let mut event =
                json!({"id":message,"sender":sender,"body":letter.text,"sender_turn_id":null});
            if let Some(at) = letter.not_before {
                event["not_before"] = json!(at);
            }
            if !files.is_empty() {
                event["attachments"] = json!(files);
            }
            event
        })?;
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
        let (sender,collection)=self.db.query_row("UPDATE dh_outbox SET state=?1,body=NULL,outcome=coalesce(outcome,?7) WHERE peer=?2 AND seq=?3 AND digest=?4
            AND seq=(SELECT min(seq) FROM dh_outbox WHERE peer=?2 AND state='queued_remote')
            AND attempted=1 AND message=(SELECT local FROM dh_ids WHERE issuer=?5 AND serial=?6 AND kind='m')
            AND (outcome IS NULL OR ?1='accepted') RETURNING sender,collection",
            params![status,peer,ack.key.seq,ack.key.digest,self.slot,ack.key.id.serial,(status=="rejected").then(||ack.decision.code())],|r|Ok((r.get::<_,String>(0)?,r.get::<_,bool>(1)?))).optional().runtime()?.ok_or_else(denied)?;
        if !collection && status == "rejected" {
            notice(core, &sender, &ack.key.id, ack.decision.code())?;
        }
        Ok(())
    }
    fn failure(&self, core: &Core, peer: i64, outcome: &Outcome) -> Result<()> {
        if let Some(op) = &outcome.operation {
            self.verify(op, self.slot, Kind::Operation)?;
            self.verify(&outcome.id, peer, Kind::Message)?;
            let (sender, old) = self
                .db
                .query_row(
                    "SELECT sender,outcome FROM dh_operations
                WHERE id=?1 AND peer=?2 AND sender<>'human' AND (message=?3 OR response IS NULL)",
                    params![op.to_string(), peer, outcome.id.to_string()],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
                )
                .optional()
                .runtime()?
                .ok_or_else(denied)?;
            let name = outcome.failure.name();
            if let Some(old) = old {
                return if old == name { Ok(()) } else { Err(denied()) };
            }
            self.db
                .execute(
                    "UPDATE dh_operations SET outcome=?2,message=?3 WHERE id=?1",
                    params![op.to_string(), name, outcome.id.to_string()],
                )
                .runtime()?;
            return notice(core, &sender, &outcome.id, name);
        }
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
        let Some((issuer,serial, name,operation)) = self
            .db
            .query_row(
                "SELECT issuer,serial,state,operation FROM dh_outcomes WHERE peer=?1 ORDER BY issuer,serial LIMIT 1",
                [peer],
                |r| Ok((r.get(0)?, r.get(1)?,r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?)),
            )
            .optional()
            .runtime()?
        else {
            return Ok(None);
        };
        let failure = match name.as_str() {
            "stale_turn" => Failure::StaleTurn,
            "failed" => Failure::Failed,
            "interrupted" => Failure::Interrupted,
            "undeliverable" => Failure::Undeliverable,
            "uncertain" => Failure::Uncertain,
            _ => return Err(invalid()),
        };
        Ok(Some(Outcome {
            id: self.id(issuer, Kind::Message, serial),
            operation: operation.map(|id| id.parse()).transpose()?,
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
        use sha2::Digest as _;
        let fingerprint = format!(
            "dh-send/1:{:x}",
            sha2::Sha256::digest(request.fingerprint())
        );
        let Request::Send(args) = &request.request else {
            return Err(invalid());
        };
        let text = args.body.required(Op::Send, "/body")?.to_owned();
        let paths = args
            .attachments
            .optional(
                Op::Send,
                "/attachments",
                "an array of absolute path strings",
            )?
            .cloned()
            .unwrap_or_default();
        let send = parcels::Send {
            caller,
            id,
            fingerprint,
            request,
            to,
            text,
        };
        self.send_parcel(send, paths).await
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
                core.atomic(|core| Scope::read(core.store().distributed())?.next_envelope(peer))
            })
            .await?
        } else {
            None
        };
        let envelope = envelope.map(|item| {
            if let Some(loss) = item.loss {
                tracing::warn!(name:"federation.transfer_lost", peer_slot=peer,
                    sequence=item.envelope.key.seq,phase=loss.phase,
                    error=&loss.error as &(dyn std::error::Error+'static),decision="skip");
            }
            item.envelope
        });
        Ok((envelope, outcome))
    }
    pub(crate) async fn accept_mail(
        &self,
        peer: i64,
        env: Envelope,
        deferred: &mut Option<(i64, Attempts)>,
    ) -> Result<Receipt> {
        let mut blocked = parcels::Blocked::Mailbox;
        let receipt = if env
            .letter
            .as_ref()
            .is_some_and(|letter| !letter.files.is_empty())
        {
            self.receive_parcel(peer, env, &mut blocked).await?
        } else {
            self.with(move |core| {
                core.atomic(|core| Scope::read(core.store().distributed())?.decide(core, peer, env))
            })
            .await?
        };
        if receipt.decision == Decision::Busy {
            blocked.record(peer, receipt.key.seq, deferred);
            return Ok(receipt);
        }
        // Revocation may resolve a busy transfer with a fileless skip.
        if let Some((seq, attempts)) = deferred.as_ref()
            && *seq == receipt.key.seq
        {
            let decision = if receipt.decision == Decision::Accepted {
                "accepted"
            } else {
                "rejected"
            };
            tracing::info!(name:"federation.transfer_resolved",peer_slot=peer,sequence=*seq,count=attempts.count,decision=decision);
            *deferred = None;
        }
        Ok(receipt)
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
                        "DELETE FROM dh_outcomes WHERE peer=?1 AND serial=?2 AND state=?3 AND issuer=?4 AND operation IS ?5",
                        params![peer, o.id.serial, o.failure.name(),o.id.issuer,o.operation.as_ref().map(ToString::to_string)],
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
                WHERE o.state IN ('uncertain','undeliverable') AND o.collection=0 AND o.notified=0 AND o.sender<>'human'").runtime()?;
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
