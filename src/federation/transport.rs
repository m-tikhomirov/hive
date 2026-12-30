//! TLS 1.3 peer streams. The authenticated certificate and the signed slot
//! must agree before either side can deliver an application frame.
use super::directory;
use super::{
    Error, Result,
    authority::{Member, Roster},
    binary, decode, denied, encode,
    enrollment::Key,
    invalid,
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
        let result = async {
            loop {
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
                                    refresh = tokio::time::Instant::now() + Duration::from_secs(5);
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
                sleep(Duration::from_secs(1)).await;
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
    crate::compatibility::contract(
        "v3/peer_protocol.json",
        &(v, Frame::Heartbeat, Frame::Directory(page)),
    );
}
