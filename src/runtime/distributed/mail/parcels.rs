//! Bound the snapshot in the same durable transaction as its sender receipt.
//! At the receiver use the ordinary publication gate through mailbox commit.
use super::*;
use crate::error::Error;
use crate::runtime::attachments::{Capture, Publication, transfer::Export};
use std::{path::PathBuf, sync::Arc};
pub(super) struct Send {
    pub caller: Caller,
    pub id: String,
    pub fingerprint: String,
    pub request: RequestEnvelope,
    pub to: Id,
    pub text: String,
}
fn busy() -> Error {
    Error::daemon_busy("Remote queue is full. Retry with the same request ID.")
}
impl Send {
    fn prior(&self, core: &Core) -> Result<Option<Value>> {
        self.caller.check(core)?;
        if self.caller.is_system() {
            return Err(denied());
        }
        if let Some(agent) = self.caller.agent_id()
            && core.store().agent_catalog(agent)?.number() < 3
        {
            return Err(denied());
        }
        self.request.request.caller_policy(&self.caller)?;
        let prior =
            core.store()
                .prior_protocol(self.caller.name(), &self.id, &self.fingerprint, 3)?;
        if prior.is_none() {
            self.request.remote_fields(
                Op::Send,
                &["target", "body", "mode", "delay_seconds", "attachments"],
            )?;
            let Request::Send(args) = &self.request.request else {
                return Err(invalid());
            };
            self.request
                .remote_enum(Op::Send, "mode", "the string next-turn")?;
            if !matches!(args.delivery_mode()?, None | Some(DeliveryMode::NextTurn)) {
                return Err(Op::Send.error(
                    hive_input::Code::ConflictingArguments,
                    "/mode",
                    "next-turn for a remote message",
                ));
            }
            if !args.delay_seconds.is_missing() {
                return Err(Op::Send.error(
                    hive_input::Code::ConflictingArguments,
                    "/delay_seconds",
                    "omit delay for a remote message",
                ));
            }
        }
        Ok(prior)
    }
    fn plan(&self, core: &Core, paths: Vec<PathBuf>) -> Result<Export> {
        let scope = Scope::read(core.store().distributed())?;
        scope.verify(&self.to, self.to.issuer, Kind::Agent)?;
        if paths.len() > crate::limits::MAX_FILES {
            return Err(Op::Send.error(
                hive_input::Code::OutOfRange,
                "/attachments",
                "at most 10 remote attachments",
            ));
        }
        if !scope.granted(self.caller.name(), &self.to)? {
            return Err(denied());
        }
        let from = scope.sender(self.caller.name())?;
        let config = core.config();
        let grant = config
            .distributed
            .file_exports
            .iter()
            .find(|g| {
                g.peer == self.to.issuer
                    && g.agent == from
                    && paths.iter().all(|p| p.starts_with(&g.root))
            })
            .ok_or_else(denied)?;
        let mut credentials = Vec::new();
        let mut configs: Vec<_> = config.loaded.iter().map(|c| c.path.clone()).collect();
        for role in config.roles.values() {
            configs.extend(role.config.iter().cloned());
            credentials.extend(role.comb.iter().map(|b| b.credential_file.clone()));
        }
        // Credentials remain pinned when a role or the global default changes.
        credentials.extend(scope.retained_credentials()?);
        let workspace = if let Some(local) = self.caller.agent_id() {
            let agent = core.store().agent(local)?;
            eligible(&agent)?;
            Some(agent.cwd)
        } else {
            None
        };
        for p in config.auth_profiles.values() {
            credentials.extend(p.api_key_file.iter().cloned());
            credentials.extend(p.adc.iter().map(|a| a.credentials_file.clone()));
        }
        credentials.extend(config.comb.iter().map(|c| c.credential_file.clone()));
        credentials.extend(
            config
                .comb_collectors
                .values()
                .map(|c| c.credential_file.clone()),
        );
        // Include exported stores even if not the local default. The external
        // service registration has its own protected directory.
        let mut stmt=scope.db.prepare("SELECT registration,json_extract(binding,'$.credential_file'),json_extract(binding,'$.root') FROM dh_knowledge_roots").runtime()?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .runtime()?;
        for row in rows {
            let (record, file, store) = row.runtime()?;
            credentials.extend([
                PathBuf::from(record),
                file.into(),
                PathBuf::from(store).join("comb.sock"),
            ]);
        }
        Ok(Export {
            private: core.state().root.clone(),
            configs,
            root: grant.root.clone(),
            credentials,
            workspace,
            paths,
        })
    }
}
impl Scope<'_> {
    pub(super) fn retained_credentials(&self) -> Result<Vec<PathBuf>> {
        // An absent or disabled collector can still drain an earlier backlog.
        let mut stmt = self
            .db
            .prepare_cached(
                "SELECT credential_file FROM comb_collectors
             UNION SELECT json_extract(data,'$.comb.credential_file') FROM agents
             UNION SELECT json_extract(data,'$.profile.api_key_file') FROM agents
             UNION SELECT json_extract(data,'$.profile.adc.credentials_file') FROM agents",
            )
            .runtime()?;
        let mut paths = Vec::new();
        for row in stmt
            .query_map([], |r| r.get::<_, Option<String>>(0))
            .runtime()?
        {
            if let Some(path) = row.runtime()? {
                paths.push(PathBuf::from(path));
            }
        }
        Ok(paths)
    }

    pub(super) fn import_allowed(core: &Core, peer: i64, to: &Id) -> bool {
        core.config()
            .distributed
            .file_imports
            .iter()
            .any(|g| g.peer == peer && g.agent == *to)
    }
    pub(super) fn capacity(&self, peer: i64, charge: i64, outbound: bool) -> Result<bool> {
        self.db.query_row("SELECT coalesce(sum(charge) FILTER(WHERE peer=?1),0)+?2<=16777216 AND coalesce(sum(charge),0)+?2<=134217728 FROM dh_parcels WHERE (root IS NOT NULL)=?3",
            params![peer,charge,outbound],|r|r.get(0)).runtime()
    }
    pub(super) fn save_transfer(
        &self,
        message: &str,
        peer: i64,
        files: &[Transfer],
        root: Option<&str>,
    ) -> Result<()> {
        let charge = transfer_size(files)?;
        if !self.capacity(peer, charge, root.is_some())? {
            return Err(busy());
        }
        let payload = root
            .map(|_| serde_json::to_string(files))
            .transpose()
            .map_err(|e| invalid().with_source(e))?;
        self.db
            .execute(
                "INSERT INTO dh_parcels(message,peer,charge,root,payload) VALUES(?1,?2,?3,?4,?5)",
                params![message, peer, charge, root, payload],
            )
            .runtime()?;
        Ok(())
    }
}
impl Shared {
    pub(super) async fn send_parcel(&self, send: Send, paths: Vec<PathBuf>) -> Result<Route> {
        let (send, parcel) = if paths.is_empty() {
            (send, None)
        } else {
            let plan = self
                .with(move |core| {
                    if let Some(old) = send.prior(core)? {
                        return Ok(Err(old));
                    }
                    let export = send.plan(core, paths)?;
                    Ok(Ok((send, export, core.daemon_lock().clone())))
                })
                .await?;
            let (send, export, owner) = match plan {
                Err(old) => return Ok(Route::Reply(old)),
                Ok(v) => v,
            };
            let slot = self
                .transfer_slots
                .clone()
                .try_acquire_owned()
                .map_err(|e| busy().with_source(e))?;
            let parcel = tokio::task::spawn_blocking(move || {
                let _held = (owner, slot);
                export.capture()
            })
            .await
            .map_err(|e| invalid().with_source(e))??;
            (send, Some(parcel))
        };
        self.with(move |core| {
            if let Some(old) = send.prior(core)? {
                return Ok(Route::Reply(old));
            }
            core.atomic(|core| {
                if let Some(agent) = send.caller.agent_id() {
                    eligible(&core.store().agent(agent)?)?;
                }
                let scope = Scope::read(core.store().distributed())?;
                let result =
                    scope.enqueue_message(send.caller.name(), send.to, send.text, parcel)?;
                core.store().remember_protocol(
                    send.caller.name(),
                    &send.id,
                    &send.fingerprint,
                    &result,
                    3,
                )?;
                Ok(Route::Reply(result))
            })
        })
        .await
    }
    pub(super) async fn receive_parcel(
        &self,
        peer: i64,
        env: Envelope,
        blocked: &mut Blocked,
    ) -> Result<Receipt> {
        // Check a duplicate before touching the filesystem. A full receiver
        // can still acknowledge an earlier commit.
        let plan = self
            .with(move |core| {
                let s = Scope::read(core.store().distributed())?;
                if let Some(decision) = s.previous(peer, &env)? {
                    return Ok(Err(Receipt {
                        key: env.key,
                        decision,
                    }));
                }
                let letter = env.letter.as_ref().ok_or_else(invalid)?;
                if !Scope::import_allowed(core, peer, &letter.to)
                    || s.recipient(core, peer, &letter.to)?.is_none()
                    || !s.capacity(peer, transfer_size(&letter.files)?, false)?
                {
                    // Retained files consume space until purge. Retrying cannot
                    // create space, and would starve unrelated mail indefinitely.
                    return core
                        .atomic(|c| Scope::read(c.store().distributed())?.decide(c, peer, env))
                        .map(Err);
                }
                Ok(Ok((
                    env,
                    core.store().attachments_dir.clone(),
                    core.state().root.clone(),
                    core.daemon_lock().clone(),
                )))
            })
            .await?;
        let (env, root, private, owner) = match plan {
            Ok(p) => p,
            Err(ack) => return Ok(ack),
        };
        let Ok(lock) = self.attachment_gate.clone().try_lock_owned() else {
            return Ok(blocked.defer(env.key, Blocked::PublicationGate));
        };
        let guard = Arc::new(lock);
        // Invalid wire content is a protocol failure. Local filesystem
        // failures are retryable and do not tear down a healthy peer link.
        for file in &env.letter.as_ref().ok_or_else(invalid)?.files {
            file.unpack()?;
        }
        let key = env.key.clone();
        let staged = tokio::task::spawn_blocking(move || {
            let _owner = owner;
            let mut capture = Capture::new(root.clone(), private)?;
            let files = &env.letter.as_ref().ok_or_else(invalid)?.files;
            let items = files
                .iter()
                .map(|f| capture.receive(f))
                .collect::<Result<Vec<_>>>()?;
            let publication = Publication {
                root,
                guard,
                files: capture.candidates(),
            };
            Ok::<_, Error>((env, items, publication, capture.publish()))
        })
        .await
        .map_err(|e| invalid().with_source(e))?;
        let (env, items, publication, result) = match staged {
            Ok(v) => v,
            Err(error) => return Ok(blocked.defer(key, Blocked::Filesystem(error))),
        };
        let seq = key.seq;
        let receipt = match result {
            Ok(()) => {
                self.with_retained(publication.guard.clone(), move |core| {
                    core.atomic(|c| {
                        Scope::read(c.store().distributed())?.deliver(c, peer, env, &items)
                    })
                })
                .await
            }
            Err(error) => Ok(blocked.defer(key, Blocked::Filesystem(error))),
        };
        if let Err(error) = self.cleanup_publication(publication).await {
            tracing::warn!(name:"federation.transfer_cleanup_failed",peer_slot=peer,sequence=seq,
                code=error.code(),error=&error as &(dyn std::error::Error+'static),decision="retain_for_recovery");
        }
        receipt
    }
}

pub(super) enum Blocked {
    Mailbox,
    PublicationGate,
    Filesystem(Error),
}
impl Blocked {
    fn defer(&mut self, key: Key, reason: Self) -> Receipt {
        *self = reason;
        Receipt {
            key,
            decision: Decision::Busy,
        }
    }

    pub(super) fn record(&self, peer: i64, seq: i64, deferred: &mut Option<(i64, Attempts)>) {
        let (sequence, counter) = deferred.get_or_insert_with(|| (seq, Attempts::default()));
        if *sequence != seq {
            *sequence = seq;
            *counter = Attempts::default();
        }
        let (phase, error) = match self {
            Self::Mailbox => ("mailbox_capacity", None),
            Self::PublicationGate => ("publication_gate", None),
            Self::Filesystem(error) => ("filesystem", Some(error)),
        };
        if counter.report(phase, error) {
            if let Some(error) = error {
                tracing::warn!(name:"federation.transfer_deferred",peer_slot=peer,
                    sequence=seq,attempt=counter.count,phase=phase,
                    error=error as &(dyn std::error::Error+'static),decision="retry");
            } else {
                tracing::warn!(name:"federation.transfer_deferred",peer_slot=peer,
                    sequence=seq,attempt=counter.count,phase=phase,decision="retry");
            }
        }
    }
}

impl Scope<'_> {
    pub(in crate::runtime) fn revoke_transfers(
        &self,
        policy: &crate::federation::operations::Policy,
    ) -> Result<(usize, usize)> {
        // Reconcile every queued file, including those behind another head
        // or destined for an offline peer, before starting the transport.
        let mut stmt = self
            .db
            .prepare(
                "SELECT o.message,o.sender,o.peer,p.root FROM dh_outbox o
            LEFT JOIN dh_parcels p ON p.message=o.message AND p.peer=o.peer
            WHERE o.has_files=1 AND o.state='queued_remote' AND o.skip=0",
            )
            .runtime()?;
        let mut revoke = Vec::new();
        let mut lost = 0;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })
            .runtime()?;
        for row in rows {
            let (message, sender, peer, root) = row.runtime()?;
            let from = self.sender(&sender)?;
            lost += usize::from(root.is_none());
            if !root.is_some_and(|root| grant(policy, peer, from.as_ref(), &root)) {
                revoke.push(message);
            }
        }
        let revoked = revoke.len() - lost;
        for id in revoke {
            self.db
                .execute("UPDATE dh_outbox SET skip=1 WHERE message=?1", [id])
                .runtime()?;
        }
        Ok((lost, revoked))
    }
    pub(super) fn outgoing_files(
        &self,
        message: &str,
        peer: i64,
        policy: &crate::federation::operations::Policy,
        from: Option<&Id>,
    ) -> Result<std::result::Result<Vec<Transfer>, Loss>> {
        let stored=self.db.query_row("SELECT root,payload FROM dh_parcels WHERE message=?1 AND peer=?2 AND root IS NOT NULL",params![message,peer],
            |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional().runtime()?;
        let Some((root, payload)) = stored else {
            return Ok(Err(Loss {
                phase: "missing",
                error: invalid(),
            }));
        };
        if !grant(policy, peer, from, &root) {
            return Ok(Err(Loss {
                phase: "grant",
                error: denied(),
            }));
        }
        Ok(match serde_json::from_str::<Vec<Transfer>>(&payload) {
            Ok(files) if !files.is_empty() => Ok(files),
            Ok(_) => Err(Loss {
                phase: "empty_payload",
                error: invalid(),
            }),
            Err(error) => Err(Loss {
                phase: "invalid_payload",
                error: invalid().with_source(error),
            }),
        })
    }
}
fn grant(
    policy: &crate::federation::operations::Policy,
    peer: i64,
    from: Option<&Id>,
    root: &str,
) -> bool {
    policy.file_exports.iter().any(|g| {
        g.peer == peer
            && g.agent.as_ref() == from
            && g.root.as_os_str() == std::ffi::OsStr::new(root)
    })
}
