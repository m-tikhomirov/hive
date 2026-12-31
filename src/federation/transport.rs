//! TLS 1.3 peer streams. The authenticated certificate and the signed slot
//! must agree before either side can deliver an application frame.
use super::Attempts;
use super::{
    Error, Result,
    authority::{Member, Roster, Signed},
    binary, denied, encode,
    enrollment::Key,
    invalid,
};
use super::{
    directory,
    mail::{self, Traffic},
};
use crate::{locks::MutexExt, runtime::Shared};
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::{sleep, timeout},
};
use tokio_rustls::{
    TlsAcceptor, TlsConnector, TlsStream,
    rustls::{
        self, ClientConfig, RootCertStore, ServerConfig,
        pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName},
        server::WebPkiClientVerifier,
    },
};

pub(super) const HOST: &str = "node.hive.invalid";
const HANDSHAKE: Duration = Duration::from_secs(6);
const CALLS: usize = 8;
#[derive(Default)]
struct Calls {
    collection_errors: Arc<std::sync::Mutex<Attempts>>,
    last_sent: u64,
    last_received: u64,
    waiting: std::collections::BTreeMap<
        u64,
        (
            tokio::time::Instant,
            tokio::sync::oneshot::Sender<mail::Answer>,
        ),
    >,
    answering: JoinSet<Result<(u64, mail::Answer)>>,
}
impl Calls {
    fn issue(
        &mut self,
        lookup: mail::Lookup,
        reply: tokio::sync::oneshot::Sender<mail::Answer>,
    ) -> Result<(u64, mail::Lookup)> {
        self.last_sent = self.last_sent.checked_add(1).ok_or_else(denied)?;
        self.waiting
            .insert(self.last_sent, (tokio::time::Instant::now(), reply));
        Ok((self.last_sent, lookup))
    }
    fn finish(&mut self, id: u64, answer: mail::Answer) -> Result<()> {
        let (_, tx) = self.waiting.remove(&id).ok_or_else(denied)?;
        // A cancelled or timed out observer no longer owns the response.
        drop(tx.send(answer));
        Ok(())
    }
    fn accept(&mut self, hub: Shared, peer: i64, id: u64, query: mail::Lookup) -> Result<()> {
        if self.last_received.checked_add(1) != Some(id) || self.answering.len() >= CALLS {
            return Err(denied());
        }
        self.last_received = id;
        let errors = self.collection_errors.clone();
        self.answering
            .spawn(async move { hub.answer(peer, query, &errors).await.map(|v| (id, v)) });
        Ok(())
    }
    fn ready(&mut self) -> Result<Option<(u64, mail::Answer)>> {
        if self
            .waiting
            .first_key_value()
            .is_some_and(|(_, (at, _))| at.elapsed() > Duration::from_secs(20))
        {
            return Err(Error::state_io_from(std::io::ErrorKind::TimedOut.into()));
        }
        self.answering
            .try_join_next()
            .map(|r| r.map_err(|e| invalid().with_source(e))?)
            .transpose()
    }
}
const MAX_FRAME: usize = 4 * 1024 * 1024;
// An exchange can carry a 1 MiB knowledge lookup and a 2 MiB answer
// alongside the ordinary letter, attachment and delivery outcome.
const MAX_TRAFFIC: usize = MAX_FRAME + 3 * 1024 * 1024;
type Stream = TlsStream<TcpStream>;
fn certificate(s: &str) -> Result<CertificateDer<'static>> {
    Ok(CertificateDer::from(binary(s)?))
}
pub(super) fn public_key(s: &str) -> Result<String> {
    use base64::Engine as _;
    let der = certificate(s)?;
    let parsed =
        rustls::server::ParsedCertificate::try_from(&der).map_err(|e| invalid().with_source(e))?;
    Ok(super::B64.encode(parsed.subject_public_key_info()))
}
pub(super) fn validate_certificate(s: &str) -> Result<()> {
    use rustls::client::danger::ServerCertVerifier as _;
    let der = certificate(s)?;
    let mut roots = RootCertStore::empty();
    roots
        .add(der.clone())
        .map_err(|e| invalid().with_source(e))?;
    let verifier = rustls::client::WebPkiServerVerifier::builder_with_provider(
        Arc::new(roots),
        Arc::new(rustls::crypto::ring::default_provider()),
    )
    .build()
    .map_err(|e| invalid().with_source(e))?;
    verifier
        .verify_server_cert(
            &der,
            &[],
            &ServerName::try_from(HOST).map_err(|e| invalid().with_source(e))?,
            &[],
            rustls::pki_types::UnixTime::now(),
        )
        .map_err(|e| invalid().with_source(e))?;
    Ok(())
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Hello {
    protocol: u32,
    trust: hive_input::compatibility::Mesh,
    federation: String,
    revision: String,
    roster_hash: String,
    slot: String,
    peer: String,
    nonce: String,
}
// One bounded counter per signed slot. Slot zero is shared by inbound
// handshakes that failed before we could authenticate their identity.
#[derive(Default)]
struct Outage(std::sync::Mutex<Attempts>);
impl Outage {
    fn failed(&self, slot: i64, phase: &'static str, error: &Error) {
        let mut counter = self.0.lock_or_panic();
        if counter.sample(phase, Some(error), std::time::Instant::now(), slot == 0) {
            let attempt = counter.count;
            drop(counter);
            if matches!(phase, "roster_sent" | "roster_queued" | "roster_pending") {
                tracing::info!(name:"federation.roster_relay",peer_slot=slot,phase=phase,attempt=attempt,decision="reconnect");
                return;
            }
            tracing::warn!(name:"federation.link_failed",peer_slot=slot, phase=phase, attempt=attempt,
                code=error.code(),error=error as &(dyn std::error::Error+'static),decision="reconnect");
        }
    }
    fn recovered(&self, slot: i64) {
        let count = std::mem::take(&mut *self.0.lock_or_panic()).count;
        if count > 0 {
            tracing::info!(name:"federation.link_restored",peer_slot=slot,count=count);
        }
    }
}
struct Handshake {
    slot: Option<i64>,
    phase: &'static str,
}
impl Handshake {
    fn new(destination: Option<i64>) -> Self {
        Self {
            slot: destination,
            phase: "tls",
        }
    }
}

#[derive(Default)]
struct ListenerFailures {
    attempts: Attempts,
    waiting_for_accept: bool,
}
impl ListenerFailures {
    fn failed(&mut self, phase: &'static str, error: &Error) {
        self.waiting_for_accept |= phase == "accept";
        if self.attempts.report(phase, Some(error)) {
            tracing::warn!(name:"federation.listener_unavailable",phase=phase,
                attempt=self.attempts.count,code=error.code(),error=error as &(dyn std::error::Error+'static),decision="retry");
        }
    }
    fn recovered(&mut self, accepted: bool) {
        if self.attempts.count > 0 && (accepted || !self.waiting_for_accept) {
            tracing::info!(name:"federation.listener_restored",count=self.attempts.count);
            *self = Self::default();
        }
    }
}

struct Session<'a> {
    mesh: &'a Mesh,
    peer: i64,
    hub: &'a Shared,
    phase: &'static str,
    health: &'a Outage,
    deferred: Option<(i64, Attempts)>,
}
struct Snapshots {
    outbound: directory::Publisher,
    inbound: directory::Receiver,
    refresh: tokio::time::Instant,
}
struct Proof {
    signed: Signed,
    authority: String,
}

pub(crate) struct Mesh {
    proof: Option<Proof>,
    updates: tokio::sync::watch::Sender<Option<Signed>>,
    failures: Vec<Outage>,
    unknown: Outage,
    roster: Roster,
    me: Member,
    accept: TlsAcceptor,
    connect: TlsConnector,
    incoming: Vec<Arc<tokio::sync::Semaphore>>,
}

impl Mesh {
    pub(super) fn new(key: &Key, roster: Roster, slot: i64) -> Result<Self> {
        let me = roster.member(slot)?.clone();
        if me.certificate != key.certificate {
            return Err(denied());
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut roots = RootCertStore::empty();
        for member in roster.members.iter().filter(|m| !m.retired) {
            roots
                .add(certificate(&member.certificate)?)
                .map_err(|e| invalid().with_source(e))?;
        }
        let roots = Arc::new(roots);
        let client_auth =
            WebPkiClientVerifier::builder_with_provider(roots.clone(), provider.clone())
                .build()
                .map_err(|e| invalid().with_source(e))?;
        let private = || -> Result<_> { Ok(PrivatePkcs8KeyDer::from(binary(&key.secret)?).into()) };
        let versions = &[&rustls::version::TLS13];
        let mut server = ServerConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(versions)
            .map_err(|e| invalid().with_source(e))?
            .with_client_cert_verifier(client_auth)
            .with_single_cert(vec![certificate(&key.certificate)?], private()?)
            .map_err(|e| invalid().with_source(e))?;
        server.send_tls13_tickets = 0;
        let mut client = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(versions)
            .map_err(|e| invalid().with_source(e))?
            .with_root_certificates(roots)
            .with_client_auth_cert(vec![certificate(&key.certificate)?], private()?)
            .map_err(|e| invalid().with_source(e))?;
        client.resumption = rustls::client::Resumption::disabled();
        let incoming = roster
            .members
            .iter()
            .map(|_| Arc::new(tokio::sync::Semaphore::new(1)))
            .collect();
        Ok(Self {
            proof: None,
            updates: tokio::sync::watch::channel(None).0,
            failures: roster.members.iter().map(|_| Outage::default()).collect(),
            unknown: Outage::default(),
            roster,
            me,
            accept: Arc::new(server).into(),
            connect: Arc::new(client).into(),
            incoming,
        })
    }

    pub(super) fn with_proof(mut self, signed: Signed, authority: String) -> Self {
        self.proof = Some(Proof { signed, authority });
        self
    }
    async fn relay(
        &self,
        stream: &mut Stream,
        remote: &Hello,
        phase: &mut &'static str,
    ) -> Result<()> {
        *phase = "roster_rejected";
        let proof = self.proof.as_ref().ok_or_else(denied)?;
        let revision = remote
            .revision
            .parse::<i64>()
            .map_err(|e| denied().with_source(e))?;
        if revision < self.roster.revision {
            *phase = "roster_transfer";
            send(stream, &proof.signed).await?;
            *phase = "roster_sent";
            return Ok(());
        }
        if revision == self.roster.revision {
            *phase = "roster_conflict";
            return Err(denied());
        }
        *phase = "roster_transfer";
        let signed: Signed = receive(stream, MAX_FRAME).await?;
        *phase = "roster_rejected";
        self.queue_roster(signed, revision, &remote.roster_hash, phase)
    }
    pub(super) fn queue_roster(
        &self,
        signed: Signed,
        revision: i64,
        hash: &str,
        phase: &mut &'static str,
    ) -> Result<()> {
        use sha2::Digest as _;
        let proof = self.proof.as_ref().ok_or_else(denied)?;
        let updated = signed.verify(&proof.authority)?;
        super::enrollment::check_update(&self.roster, &updated)?;
        if updated.revision != revision
            || hash != format!("{:x}", sha2::Sha256::digest(encode(&updated)?))
        {
            return Err(denied());
        }
        let local = updated
            .member(self.me.slot)
            .inspect_err(|_| *phase = "local_retired")?;
        if local.certificate != self.me.certificate {
            *phase = "local_key_changed";
            return Err(denied());
        }
        // One valid successor suffices. If another peer is further ahead,
        // the next connection will continue from the newly persisted roster.
        let queued = self.updates.send_if_modified(|pending| {
            if pending.is_some() {
                return false;
            }
            *pending = Some(signed);
            true
        });
        *phase = if queued {
            "roster_queued"
        } else {
            "roster_pending"
        };
        Ok(())
    }
    #[cfg(test)]
    pub(super) async fn handshake(
        &self,
        socket: TcpStream,
        destination: Option<i64>,
    ) -> Result<(Stream, i64)> {
        self.authenticate(socket, destination, &mut Handshake::new(destination))
            .await
    }
    async fn authenticate(
        &self,
        socket: TcpStream,
        destination: Option<i64>,
        context: &mut Handshake,
    ) -> Result<(Stream, i64)> {
        socket.set_nodelay(true).map_err(Error::state_io_from)?;
        let mut stream: Stream = if destination.is_some() {
            self.connect
                .connect(
                    ServerName::try_from(HOST).map_err(|e| invalid().with_source(e))?,
                    socket,
                )
                .await
                .map_err(Error::state_io_from)?
                .into()
        } else {
            self.accept
                .accept(socket)
                .await
                .map_err(Error::state_io_from)?
                .into()
        };
        let [cert] = stream.get_ref().1.peer_certificates().ok_or_else(denied)? else {
            return Err(denied());
        };
        let actual = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, cert);
        let peer = self
            .roster
            .members
            .iter()
            .find(|m| !m.retired && m.certificate == actual)
            .ok_or_else(denied)?;
        context.slot = Some(peer.slot);
        context.phase = "peer_identity";
        if match destination {
            Some(slot) => peer.slot != slot || slot <= self.me.slot,
            None => peer.slot >= self.me.slot,
        } {
            return Err(denied());
        }
        context.phase = "hello_protocol";
        let hello = Hello {
            protocol: 1,
            trust: hive_input::compatibility::Mesh::TrustedMesh,
            federation: self.roster.federation.clone(),
            revision: self.roster.revision.to_string(),
            roster_hash: {
                use sha2::Digest as _;
                format!("{:x}", sha2::Sha256::digest(encode(&self.roster)?))
            },
            slot: self.me.slot.to_string(),
            peer: peer.slot.to_string(),
            nonce: uuid::Uuid::new_v4().to_string(),
        };
        send(&mut stream, &hello).await?;
        let remote: Hello = receive(&mut stream, 1024).await?;
        if remote.protocol != hello.protocol
            || remote.federation != hello.federation
            || remote.slot != hello.peer
            || remote.peer != hello.slot
        {
            return Err(denied());
        }
        uuid::Uuid::parse_str(&remote.nonce).map_err(|e| denied().with_source(e))?;
        if remote.roster_hash != hello.roster_hash || remote.revision != hello.revision {
            self.relay(&mut stream, &remote, &mut context.phase).await?;
            // Neither side admits application traffic until a fresh TLS
            // connection agrees on the new roster.
            return Err(denied());
        }
        Ok((stream, peer.slot))
    }
    pub(crate) fn log_installation(&self) {
        let count = self.roster.members.iter().filter(|m| !m.retired).count();
        tracing::info!(name:"federation.roster_installed",sequence=self.roster.revision,count=count);
    }
    fn bind(&self) -> Result<TcpListener> {
        let socket = std::net::TcpListener::bind(self.me.address).map_err(Error::state_io_from)?;
        socket.set_nonblocking(true).map_err(Error::state_io_from)?;
        TcpListener::from_std(socket).map_err(Error::state_io_from)
    }

    async fn link(
        &self,
        socket: TcpStream,
        outbound: Option<i64>,
        delay: Option<&mut u64>,
        hub: &Shared,
    ) {
        let mut context = Handshake::new(outbound);
        if let Err(error) = self.run_link(socket, delay, hub, &mut context).await {
            self.failed(context.slot, context.phase, &error);
        }
    }
    async fn run_link(
        &self,
        socket: TcpStream,
        delay: Option<&mut u64>,
        hub: &Shared,
        context: &mut Handshake,
    ) -> Result<()> {
        let (stream, peer) = timeout(HANDSHAKE, self.authenticate(socket, context.slot, context))
            .await
            .map_err(|e| invalid().with_source(e))??;
        context.phase = "duplicate_link";
        let i = usize::try_from(peer - 1).map_err(|e| invalid().with_source(e))?;
        let _active = self
            .incoming
            .get(i)
            .ok_or_else(invalid)?
            .try_acquire()
            .map_err(|e| denied().with_source(e))?;
        let health = self.failures.get(i).ok_or_else(invalid)?;
        let mut session = Session {
            mesh: self,
            peer,
            hub,
            health,
            phase: "directory",
            deferred: None,
        };
        let result = tokio::select! {
            result=session.run(stream,delay)=>result,
            never=hub.collect_from(peer)=>match never{},
        };
        // The active permit stays held until disconnection is committed.
        let result = crate::observability::settle(
            result,
            hub.disconnect_peer(peer).await,
            "peer_disconnect",
        );
        if let Err(e) = result {
            health.failed(peer, session.phase, &e);
        }
        Ok(())
    }
    fn failed(&self, slot: Option<i64>, phase: &'static str, error: &Error) {
        if let Some(slot) = slot
            && let Ok(index) = usize::try_from(slot - 1)
            && let Some(health) = self.failures.get(index)
        {
            health.failed(slot, phase, error);
        } else {
            self.unknown.failed(0, phase, error);
        }
    }
    async fn dial(&self, m: &Member, hub: &Shared) {
        let mut delay = 250;
        loop {
            let result = timeout(HANDSHAKE, TcpStream::connect(m.address)).await;
            match result {
                Ok(Ok(socket)) => {
                    self.link(socket, Some(m.slot), Some(&mut delay), hub).await;
                }
                Ok(Err(e)) => self.failed(Some(m.slot), "connect", &Error::state_io_from(e)),
                Err(e) => self.failed(Some(m.slot), "connect_timeout", &invalid().with_source(e)),
            }
            let jitter = u64::from(uuid::Uuid::new_v4().as_bytes()[0]);
            sleep(Duration::from_millis(delay + jitter)).await;
            delay = (delay * 2).min(15000);
        }
    }
    pub(crate) async fn serve(
        self: Arc<Self>,
        shutdown: Arc<AtomicBool>,
        hub: Option<Shared>,
    ) -> Result<()> {
        let mut current = self;
        loop {
            let mut updates = current.updates.subscribe();
            current
                .serve_revision(&shutdown, hub.as_ref(), &mut updates)
                .await?;
            if shutdown.load(Ordering::Relaxed) {
                return Ok(());
            }
            let next = updates.borrow_and_update().clone().ok_or_else(invalid)?;
            current = hub
                .as_ref()
                .ok_or_else(invalid)?
                .install_roster(next)
                .await?;
        }
    }
    async fn serve_revision(
        self: &Arc<Self>,
        shutdown: &AtomicBool,
        hub: Option<&Shared>,
        updates: &mut tokio::sync::watch::Receiver<Option<Signed>>,
    ) -> Result<()> {
        let mut peers = JoinSet::new();
        for m in self
            .roster
            .members
            .iter()
            .filter(|m| !m.retired && m.slot > self.me.slot)
        {
            let m = m.clone();
            let mesh = self.clone();
            let hub = hub.cloned().ok_or_else(invalid)?;
            peers.spawn(async move {
                mesh.dial(&m, &hub).await;
            });
        }
        let mut listener = None;
        let mut failures = ListenerFailures::default();
        let mut retry = tokio::time::Instant::now();
        let mut delay = 250;
        let mut result = loop {
            if shutdown.load(Ordering::Relaxed) {
                break Ok(());
            }
            tokio::select! {
                changed = updates.changed() => {
                    break changed.map_err(|e|invalid().with_source(e));
                }
                ()=tokio::time::sleep_until(retry),if listener.is_none()=>{
                    match self.bind(){
                        Ok(socket)=>{failures.recovered(false);listener=Some(socket);},
                        Err(e)=>{
                            failures.failed("bind",&e);
                            retry=tokio::time::Instant::now()+Duration::from_millis(delay);
                            delay=(delay*2).min(15_000);
                        }
                    }
                }
                value=accept(listener.as_ref()),if listener.is_some() && peers.len()<self.roster.members.len()+16=>{
                    match value{
                        Ok((socket,_))=>{
                            failures.recovered(true);
                            delay=250;
                            let mesh=self.clone();
                            let Some(hub)=hub.cloned() else {continue;};
                            peers.spawn(async move{
                                mesh.link(socket,None,None,&hub).await;
                            });
                        }
                        Err(e)=>{
                            failures.failed("accept",&Error::state_io_from(e));
                            listener=None;
                            retry=tokio::time::Instant::now()+Duration::from_millis(delay);
                            delay=(delay*2).min(15_000);
                        }
                    }
                }
                Some(done)=peers.join_next(),if !peers.is_empty()=>{
                    if let Err(e)=done{break Err(damaged_transport(e))}
                }
                ()=sleep(Duration::from_millis(100))=>{}
            }
        };
        peers.abort_all();
        while let Some(done) = peers.join_next().await {
            if let Err(e) = done
                && !e.is_cancelled()
            {
                result =
                    crate::observability::settle(result, Err(damaged_transport(e)), "peer_join");
            }
        }
        if let Some(hub) = hub {
            result = crate::observability::settle(
                result,
                hub.disconnect_all_peers().await,
                "peers_shutdown",
            );
        }
        result
    }
}
async fn accept(
    listener: Option<&TcpListener>,
) -> std::io::Result<(TcpStream, std::net::SocketAddr)> {
    match listener {
        Some(l) => l.accept().await,
        None => std::future::pending().await,
    }
}
impl Session<'_> {
    async fn cut(
        &self,
        snapshots: &mut Snapshots,
        read: &mut tokio::io::ReadHalf<Stream>,
        write: &mut tokio::io::WriteHalf<Stream>,
    ) -> Result<()> {
        let (hub, peer) = (self.hub, self.peer);
        let (policy, visible) = hub.export_projection(peer).await?;
        let pages = snapshots.outbound.pages(
            &self.mesh.roster.federation,
            self.mesh.me.slot,
            policy,
            visible,
        )?;
        // An authenticated revocation becomes effective even if the
        // other direction fails to send its own concurrent snapshot.
        let (sent, received) = tokio::join!(
            timeout(Duration::from_secs(15), async {
                for page in pages {
                    send(write, &Frame::Directory(page)).await?;
                }
                Ok::<_, Error>(())
            }),
            timeout(Duration::from_secs(15), async {
                loop {
                    let Frame::Directory(page) = receive(read, MAX_FRAME).await? else {
                        return Err(denied());
                    };
                    let policy = page.snapshot_start();
                    let cut = snapshots
                        .inbound
                        .accept(&self.mesh.roster.federation, peer, page)?;
                    if let Some(cut) = cut {
                        if cut.changed() || snapshots.refresh <= tokio::time::Instant::now() {
                            hub.apply_directory(peer, cut).await?;
                            snapshots.refresh =
                                tokio::time::Instant::now() + Duration::from_secs(5);
                        }
                        return Ok(());
                    }
                    if let Some(policy) = policy {
                        hub.begin_snapshot(peer, policy).await?;
                    }
                }
            })
        );
        let sent = sent
            .map_err(|e| invalid().with_source(e))
            .and_then(std::convert::identity);
        let received = received
            .map_err(|e| invalid().with_source(e))
            .and_then(std::convert::identity);
        crate::observability::settle(received, sent, "directory_exchange")
    }
    async fn settle(
        &mut self,
        returned: Traffic,
        key: Option<&mail::Key>,
        expected: Option<mail::Outcome>,
    ) -> Result<()> {
        let (hub, peer) = (self.hub, self.peer);
        if returned.envelope.is_some()
            || returned.outcome.is_some()
            || returned.lookup.is_some()
            || returned.receipt.as_ref().map(|a| &a.key) != key
            || returned.confirmation != expected
            || returned.answer.is_some()
        {
            return Err(denied());
        }
        self.phase = "settlement";
        if let Some(ack) = returned.receipt {
            if ack.decision == mail::Decision::Busy {
                sleep(Duration::from_millis(100)).await;
            } else {
                hub.settle_mail(peer, ack).await?;
            }
        }
        if let Some(o) = returned.confirmation {
            hub.confirm_outcome(peer, o).await?;
        }
        Ok(())
    }
    async fn exchange_inventory(
        &mut self,
        mut read: &mut tokio::io::ReadHalf<Stream>,
        mut write: &mut tokio::io::WriteHalf<Stream>,
    ) -> Result<()> {
        let (hub, peer) = (self.hub, self.peer);
        self.phase = "inventory";
        let info = hub.inventory.as_deref().ok_or_else(invalid)?;
        let (sent, received) = timeout(Duration::from_secs(15), async {
            tokio::join!(
                send(&mut write, info),
                receive::<directory::Inventory>(&mut read, MAX_FRAME)
            )
        })
        .await
        .map_err(|e| invalid().with_source(e))?;
        sent?;
        hub.accept_inventory(peer, received?).await?;
        Ok(())
    }
    async fn run(&mut self, stream: Stream, mut delay: Option<&mut u64>) -> Result<()> {
        let (hub, peer) = (self.hub, self.peer);
        let (mut read, mut write) = tokio::io::split(stream);
        self.exchange_inventory(&mut read, &mut write).await?;
        let mut snapshots = Snapshots {
            outbound: directory::Publisher::default(),
            inbound: directory::Receiver::default(),
            refresh: tokio::time::Instant::now(),
        };
        let mut queries = hub.register_link(peer).await;
        let mut pending = Traffic::default();
        // Link-local numbers are never reused across streams. Disconnect
        // drops every waiter and cancels any unfinished service work.
        let mut calls = Calls::default();
        let mut tick = 0;
        loop {
            if tick == 0 {
                self.phase = "directory";
                self.cut(&mut snapshots, &mut read, &mut write).await?;
            }
            tick = (tick + 1) % 10;
            // Each direction may send one envelope. The next exchange
            // carries its receipt. Keep the expected identities on the
            // connection stack, never in a shared reconnect queue.
            self.phase = "outbox";
            let (envelope, outcome) = hub.next_mail(peer, true, true).await?;
            self.phase = "rpc";
            let answer = calls.ready()?;
            let lookup = if calls.waiting.len() < CALLS {
                queries
                    .try_recv()
                    .ok()
                    .and_then(|(q, tx, start)| {
                        (!tx.is_closed() && start.send(()).is_ok()).then_some((q, tx))
                    })
                    .map(|(q, tx)| calls.issue(q, tx))
                    .transpose()?
            } else {
                None
            };
            let key = envelope.as_ref().map(|e| e.key.clone());
            let expected = outcome.clone();
            let send_packet = Traffic {
                answer,
                envelope,
                outcome,
                lookup,
                ..std::mem::take(&mut pending)
            };
            self.phase = "exchange";
            let received = exchange(&mut read, &mut write, send_packet).await?;
            if received.receipt.is_some() || received.confirmation.is_some() {
                return Err(denied());
            }
            self.phase = "admission";
            if let Some(env) = received.envelope {
                pending.receipt = Some(hub.accept_mail(peer, env, &mut self.deferred).await?);
            }
            if let Some(o) = received.outcome {
                pending.confirmation = Some(hub.accept_outcome(peer, o).await?);
            }
            if let Some((id, value)) = received.answer {
                calls.finish(id, value)?;
            }
            if let Some((id, q)) = received.lookup {
                calls.accept(hub.clone(), peer, id, q)?;
            }
            if key.is_some()
                || expected.is_some()
                || pending.receipt.is_some()
                || pending.confirmation.is_some()
            {
                self.phase = "receipt";
                let returned =
                    exchange(&mut read, &mut write, std::mem::take(&mut pending)).await?;
                self.settle(returned, key.as_ref(), expected).await?;
            } else {
                sleep(Duration::from_millis(100)).await;
            }
            if let Some(delay) = delay.take() {
                *delay = 250;
            }
            self.health.recovered(peer);
        }
    }
}
fn damaged_transport(e: tokio::task::JoinError) -> Error {
    Error::daemon_stopping("Distributed Hive peer service stopped unexpectedly.").with_source(e)
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, tag = "type", rename_all = "snake_case")]
enum Frame {
    Heartbeat,
    Directory(directory::Page),
    Traffic(Box<Traffic>),
}
async fn exchange(
    read: &mut (impl tokio::io::AsyncRead + Unpin),
    write: &mut (impl tokio::io::AsyncWrite + Unpin),
    packet: mail::Traffic,
) -> Result<Traffic> {
    let frame = Frame::Traffic(Box::new(packet));
    let (sent, received) = timeout(Duration::from_secs(15), async {
        tokio::join!(
            send_bounded(write, &frame, MAX_TRAFFIC),
            receive::<Frame>(read, MAX_TRAFFIC)
        )
    })
    .await
    .map_err(|e| invalid().with_source(e))?;
    sent?;
    match received? {
        Frame::Traffic(packet) => Ok(*packet),
        _ => Err(denied()),
    }
}
async fn send(
    stream: &mut (impl tokio::io::AsyncWrite + Unpin),
    value: &impl Serialize,
) -> Result<()> {
    send_bounded(stream, value, MAX_FRAME).await
}
async fn send_bounded(
    stream: &mut (impl tokio::io::AsyncWrite + Unpin),
    value: &impl Serialize,
    limit: usize,
) -> Result<()> {
    let bytes = encode(value)?;
    if bytes.len() > limit {
        return Err(invalid());
    }
    let len = u32::try_from(bytes.len()).map_err(|e| invalid().with_source(e))?;
    stream.write_u32(len).await.map_err(Error::state_io_from)?;
    stream
        .write_all(&bytes)
        .await
        .map_err(Error::state_io_from)?;
    stream.flush().await.map_err(Error::state_io_from)
}
// Strict versioned frames use named objects at every depth, except actual
// tuples. Serde alone accepts positional arrays for named structs.
fn wire_record<T: serde::de::DeserializeOwned + Serialize>(bytes: &[u8]) -> Result<T> {
    let raw = hive_input::decode::json_value(bytes).map_err(|e| invalid().with_source(e))?;
    let parsed = T::deserialize(&raw).map_err(|e| invalid().with_source(e))?;
    if !raw.is_object()
        || serde_json::to_value(&parsed).map_err(|e| invalid().with_source(e))? != raw
    {
        return Err(invalid());
    }
    Ok(parsed)
}

async fn receive<T: serde::de::DeserializeOwned + Serialize>(
    stream: &mut (impl tokio::io::AsyncRead + Unpin),
    limit: usize,
) -> Result<T> {
    let n = usize::try_from(stream.read_u32().await.map_err(Error::state_io_from)?)
        .map_err(|e| invalid().with_source(e))?;
    if n == 0 || n > limit {
        return Err(invalid());
    }
    let mut bytes = vec![0; n];
    stream
        .read_exact(&mut bytes)
        .await
        .map_err(Error::state_io_from)?;
    wire_record(&bytes)
}

#[cfg(test)]
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "The fixture pins a complete two-way exchange with shared identifiers"
)]
fn peer_protocol_contract() {
    use super::id::{Id, Kind};
    let v = Hello {
        protocol: 1,
        trust: hive_input::compatibility::Mesh::TrustedMesh,
        federation: "0".repeat(32),
        revision: "1".into(),
        roster_hash: "a".repeat(64),
        slot: "1".into(),
        peer: "2".into(),
        nonce: uuid::Uuid::nil().to_string(),
    };
    let mut preliminary = serde_json::to_value(&v).unwrap();
    preliminary.as_object_mut().unwrap().remove("trust");
    assert!(wire_record::<Hello>(&encode(&preliminary).unwrap()).is_err());
    let page = directory::Publisher::default()
        .pages(
            &v.federation,
            1,
            1,
            [(
                7,
                directory::Summary {
                    approval: None,
                    name: Some("reviewer".into()),
                    role: None,
                    state: "idle".into(),
                },
            )]
            .into(),
        )
        .unwrap()
        .pop()
        .unwrap();
    let id = Id {
        federation: v.federation.clone(),
        issuer: 1,
        kind: Kind::Message,
        serial: 12,
    };
    let letter = mail::Letter {
        collection: false,
        not_before: Some(100),
        from: None,
        to: Id {
            issuer: 2,
            kind: Kind::Agent,
            ..id.clone()
        },
        text: "hello".into(),
        files: Vec::new(),
    };
    let key = mail::Key::new(1, id.clone(), &letter).unwrap();
    let packet = Traffic {
        envelope: Some(mail::Envelope {
            key: key.clone(),
            letter: Some(letter),
        }),
        lookup: Some((1, mail::Lookup::Result { id: id.clone() })),
        ..Traffic::default()
    };
    let reply = Traffic {
        receipt: Some(mail::Receipt {
            key,
            decision: mail::Decision::Accepted,
        }),
        confirmation: Some(mail::Outcome {
            operation: None,
            id,
            failure: mail::Failure::Interrupted,
        }),
        answer: Some((1, mail::Answer::Expired)),
        ..Traffic::default()
    };
    crate::compatibility::contract(
        "v3/peer_protocol.json",
        &(
            v,
            serde_json::from_value::<directory::Inventory>(
                serde_json::json!({"projects":{},"operations":["agents","status"],"combs":[]}),
            )
            .unwrap(),
            super::operations::Operation::Agents {
                network: "0".repeat(32),
                owner: 1,
                after: 0,
                limit: 200,
            },
            Frame::Heartbeat,
            Frame::Directory(page),
            Frame::Traffic(Box::new(packet)),
            Frame::Traffic(Box::new(reply)),
            collection_contract(),
            super::operations::Operation::Seal {
                token: super::operations::Token {
                    id: Id {
                        federation: "0".repeat(32),
                        issuer: 1,
                        kind: Kind::Operation,
                        serial: 17,
                    },
                    nonce: uuid::Uuid::nil().to_string(),
                    digest: "a".repeat(64),
                },
            },
        ),
    );
}

#[cfg(test)]
#[tokio::test]
async fn slow_service_does_not_hold_other_peer_replies() {
    async fn next(calls: &mut Calls) -> u64 {
        timeout(Duration::from_secs(2), async {
            loop {
                if let Some((id, reply)) = calls.ready().unwrap() {
                    calls.finish(id, reply).unwrap();
                    return id;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap()
    }
    let mut calls = Calls::default();
    let (tx1, mut rx1) = tokio::sync::oneshot::channel();
    let (tx2, rx2) = tokio::sync::oneshot::channel();
    let lookup = || mail::Lookup::Result {
        id: format!("dh1.{}.1.m.1", "a".repeat(32)).parse().unwrap(),
    };
    let (first, _) = calls.issue(lookup(), tx1).unwrap();
    let (second, _) = calls.issue(lookup(), tx2).unwrap();
    let (gate, held) = tokio::sync::oneshot::channel();
    calls.answering.spawn(async move {
        held.await.unwrap();
        Ok((first, mail::Answer::Expired))
    });
    calls
        .answering
        .spawn(async move { Ok((second, mail::Answer::Expired)) });
    assert_eq!(next(&mut calls).await, second);
    assert!(matches!(rx2.await.unwrap(), mail::Answer::Expired));
    assert!(matches!(
        rx1.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Empty)
    ));
    assert!(calls.finish(second, mail::Answer::Expired).is_err());
    gate.send(()).unwrap();
    assert_eq!(next(&mut calls).await, first);
    assert!(matches!(rx1.await.unwrap(), mail::Answer::Expired));
}

#[test]
fn rebind_is_not_recovery_after_an_accept_error() {
    let mut listener = ListenerFailures::default();
    for n in 1..=3 {
        listener.failed("accept", &denied());
        listener.recovered(false);
        assert_eq!(listener.attempts.count, n);
    }
    listener.recovered(true);
    assert_eq!(listener.attempts.count, 0);
    listener.failed("bind", &denied());
    listener.recovered(false);
    assert_eq!(listener.attempts.count, 0);
}

#[test]
fn frames_require_unique_keys_and_nested_named_objects() {
    let raw = serde_json::json!({"type":"traffic","receipt":null,"confirmation":null,"answer":null,
        "envelope":{"key":{"seq":1,"id":format!("dh1.{}.2.m.1","a".repeat(32)),"digest":"x"},"letter":null},
        "outcome":null,"lookup":null});
    wire_record::<Frame>(&encode(&raw).unwrap()).unwrap();
    let mut array = raw.clone();
    array["envelope"]["key"] = serde_json::json!([1, raw["envelope"]["key"]["id"], "x"]);
    assert!(wire_record::<Frame>(&encode(&array).unwrap()).is_err());
    let duplicate = raw.to_string().replace("\"seq\":1", "\"seq\":2,\"seq\":1");
    assert!(wire_record::<Frame>(duplicate.as_bytes()).is_err());
}

#[cfg(test)]
fn collection_contract() -> serde_json::Value {
    use super::{
        id::{Id, Kind},
        operations::{Change, Collection},
    };
    use crate::runtime::api::joins::{JoinMember, JoinOutcome, JoinOutput};
    let key = Id {
        federation: "0".repeat(32),
        issuer: 1,
        kind: Kind::Operation,
        serial: 22,
    };
    let launch = |one_shot, scope| Change::Spawn {
        one_shot,
        collection: Some(scope),
        project: "code".into(),
        role: "worker".into(),
        body: "go".into(),
        name: None,
        sandbox: None,
    };
    let remote = |kind, serial| Id {
        issuer: 2,
        kind,
        serial,
        ..key.clone()
    };
    let member = JoinMember {
        held_for_build: None,
        position: 0,
        message_id: remote(Kind::Message, 22).to_string(),
        target: remote(Kind::Agent, 11).to_string(),
        outcome: JoinOutcome::Completed,
        reason: None,
        output: Some(JoinOutput {
            text: "answer".into(),
            read_target: Some(format!("artifact:{}", remote(Kind::Artifact, 24))),
        }),
        output_selection: Some(crate::runtime::domain::OutputSelection::FinalAnswer),
        output_partial: false,
        task_completed: None,
        delivered: false,
    };
    let lookups = [
        mail::Lookup::Collection { key: key.clone() },
        mail::Lookup::Overflow {
            key: key.clone(),
            completed: false,
            offset: 0,
        },
        mail::Lookup::Release { key: key.clone() },
    ];
    let replies = [
        mail::Answer::Collection {
            key: key.clone(),
            member: None,
        },
        mail::Answer::Collection {
            key: key.clone(),
            member: Some(Box::new(member)),
        },
        mail::Answer::Released { key },
    ];
    serde_json::json!([
        lookups,
        replies,
        launch(true, Collection::Task),
        launch(false, Collection::Turn)
    ])
}
