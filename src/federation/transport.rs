//! TLS 1.3 peer streams. The authenticated certificate and the signed slot
//! must agree before either side can deliver an application frame.
use super::{
    Error, Result,
    authority::{Member, Roster},
    binary, decode, denied, encode,
    enrollment::Key,
    invalid,
};
use super::{
    directory,
    mail::{self, Traffic},
};
use crate::runtime::Shared;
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
        self.answering
            .spawn(async move { hub.answer(peer, query).await.map(|v| (id, v)) });
        Ok(())
    }
    fn ready(&mut self) -> Result<Option<(u64, mail::Answer)>> {
        if self
            .waiting
            .first_key_value()
            .is_some_and(|(_, (at, _))| at.elapsed() > Duration::from_secs(20))
        {
            return Err(denied());
        }
        self.answering
            .try_join_next()
            .map(|r| r.map_err(|e| invalid().with_source(e))?)
            .transpose()
    }
}
const MAX_FRAME: usize = 2 * 1024 * 1024;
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
    federation: String,
    revision: String,
    roster_hash: String,
    slot: String,
    peer: String,
    nonce: String,
}
pub(crate) struct Mesh {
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
            roster,
            me,
            accept: Arc::new(server).into(),
            connect: Arc::new(client).into(),
            incoming,
        })
    }

    pub(super) async fn handshake(
        &self,
        socket: TcpStream,
        destination: Option<i64>,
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
        if match destination {
            Some(slot) => peer.slot != slot || slot <= self.me.slot,
            None => peer.slot >= self.me.slot,
        } {
            return Err(denied());
        }
        let hello = Hello {
            protocol: 1,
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
            || remote.roster_hash != hello.roster_hash
            || remote.revision != hello.revision
            || remote.slot != hello.peer
            || remote.peer != hello.slot
            || uuid::Uuid::parse_str(&remote.nonce).is_err()
        {
            return Err(denied());
        }
        Ok((stream, peer.slot))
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
        mut delay: Option<&mut u64>,
        hub: &Shared,
    ) -> Result<()> {
        let (stream, peer) = timeout(HANDSHAKE, self.handshake(socket, outbound))
            .await
            .map_err(|e| invalid().with_source(e))??;
        let i = usize::try_from(peer - 1).map_err(|e| invalid().with_source(e))?;
        let _active = self
            .incoming
            .get(i)
            .ok_or_else(invalid)?
            .try_acquire()
            .map_err(|e| denied().with_source(e))?;
        let (mut read, mut write) = tokio::io::split(stream);
        let mut outbound = directory::Publisher::default();
        let mut inbound = directory::Receiver::default();
        let mut refresh = tokio::time::Instant::now();
        let mut queries = hub.register_link(peer).await;
        let mut pending = Traffic::default();
        // Link-local numbers are never reused across streams. Disconnect
        // drops every waiter and cancels any unfinished service work.
        let mut calls = Calls::default();
        let mut tick = 0;
        let result = async {
            loop {
                if tick == 0 {
                    let (policy, visible) = hub.export_projection(peer).await?;
                    let pages =
                        outbound.pages(&self.roster.federation, self.me.slot, policy, visible)?;
                    // An authenticated revocation becomes effective even if the
                    // other direction fails to send its own concurrent snapshot.
                    let (sent, received) = tokio::join!(
                        timeout(Duration::from_secs(15), async {
                            for page in pages {
                                send(&mut write, &Frame::Directory(page)).await?;
                            }
                            Ok::<_, Error>(())
                        }),
                        timeout(Duration::from_secs(15), async {
                            loop {
                                let Frame::Directory(page) = receive(&mut read, MAX_FRAME).await?
                                else {
                                    return Err(denied());
                                };
                                let policy = page.snapshot_start();
                                let cut = inbound.accept(&self.roster.federation, peer, page)?;
                                if let Some(cut) = cut {
                                    if cut.changed() || refresh <= tokio::time::Instant::now() {
                                        hub.apply_directory(peer, cut).await?;
                                        refresh =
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
                    received.map_err(|e| invalid().with_source(e))??;
                    sent.map_err(|e| invalid().with_source(e))??;
                    if let Some(delay) = delay.take() {
                        *delay = 250;
                    }
                }
                tick = (tick + 1) % 10;
                // Each direction may send one envelope. The next exchange
                // carries its receipt. Keep the expected identities on the
                // connection stack, never in a shared reconnect queue.
                let (envelope, outcome) = hub.next_mail(peer, true, true).await?;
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
                    envelope,
                    outcome,
                    lookup,
                    answer,
                    ..std::mem::take(&mut pending)
                };
                let received = exchange(&mut read, &mut write, send_packet).await?;
                if received.receipt.is_some() || received.confirmation.is_some() {
                    return Err(denied());
                }
                if let Some(env) = received.envelope {
                    pending.receipt = Some(hub.accept_mail(peer, env).await?);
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
                    let returned =
                        exchange(&mut read, &mut write, std::mem::take(&mut pending)).await?;
                    if returned.envelope.is_some()
                        || returned.outcome.is_some()
                        || returned.lookup.is_some()
                        || returned.receipt.as_ref().map(|a| &a.key) != key.as_ref()
                        || returned.confirmation != expected
                        || returned.answer.is_some()
                    {
                        return Err(denied());
                    }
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
                } else {
                    sleep(Duration::from_millis(100)).await;
                }
            }
        }
        .await;
        // Release the connection permit only after publishing disconnection.
        hub.disconnect_peer(peer).await?;
        result
    }
    async fn dial(&self, m: &Member, hub: &Shared) {
        let mut delay = 250;
        loop {
            let result = timeout(HANDSHAKE, TcpStream::connect(m.address)).await;
            if let Ok(Ok(socket)) = result {
                observe(self.link(socket, Some(m.slot), Some(&mut delay), hub).await);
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
        let mut peers = JoinSet::new();
        for m in self
            .roster
            .members
            .iter()
            .filter(|m| !m.retired && m.slot > self.me.slot)
            .cloned()
        {
            let mesh = self.clone();
            let hub = hub.clone().ok_or_else(invalid)?;
            peers.spawn(async move {
                mesh.dial(&m, &hub).await;
            });
        }
        let mut listener = None;
        let mut retry = tokio::time::Instant::now();
        let mut delay = 250;
        let result = loop {
            if shutdown.load(Ordering::Relaxed) {
                break Ok(());
            }
            tokio::select! {
                ()=tokio::time::sleep_until(retry),if listener.is_none()=>{
                    match self.bind(){
                        Ok(socket)=>listener=Some(socket),
                        Err(e)=>{
                            tracing::warn!(name:"federation.listener_unavailable",code=e.code(),decision="retry");
                            retry=tokio::time::Instant::now()+Duration::from_millis(delay);
                            delay=(delay*2).min(15_000);
                        }
                    }
                }
                value=accept(listener.as_ref()),if listener.is_some() && peers.len()<self.roster.members.len()+16=>{
                    match value{
                        Ok((socket,_))=>{
                            delay=250;
                            let mesh=self.clone();
                            let Some(hub)=hub.clone() else {continue;};
                            peers.spawn(async move{
                                observe(mesh.link(socket,None,None,&hub).await);
                            });
                        }
                        Err(e)=>{
                            tracing::warn!(name:"federation.accept_failed",error=&e as &(dyn std::error::Error+'static),decision="retry");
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
                return Err(damaged_transport(e));
            }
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
fn observe(result: Result<()>) {
    if let Err(e) = result {
        tracing::debug!(name:"federation.link_closed",code=e.code(),decision="reconnect");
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
        tokio::join!(send(write, &frame), receive::<Frame>(read, MAX_FRAME))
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
    let bytes = encode(value)?;
    if bytes.len() > MAX_FRAME {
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
async fn receive<T: serde::de::DeserializeOwned>(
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
    decode(&bytes)
}

#[cfg(test)]
#[test]
fn peer_protocol_contract() {
    let v = Hello {
        protocol: 1,
        federation: "0".repeat(32),
        revision: "1".into(),
        roster_hash: "a".repeat(64),
        slot: "1".into(),
        peer: "2".into(),
        nonce: uuid::Uuid::nil().to_string(),
    };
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
    use super::id::{Id, Kind};
    let id = Id {
        federation: v.federation.clone(),
        issuer: 1,
        kind: Kind::Message,
        serial: 12,
    };
    let letter = mail::Letter {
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
            Frame::Heartbeat,
            Frame::Directory(page),
            Frame::Traffic(Box::new(packet)),
            Frame::Traffic(Box::new(reply)),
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
