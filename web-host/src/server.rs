//! Accept local connections until the command is told to stop.
use crate::{Api, Shared, routes, write_deadline::WriteDeadline};
use hyper::{server::conn::http1, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{io, sync::Arc, time::Duration};
use tokio::{
    net::{TcpListener, TcpStream},
    signal::unix::{SignalKind, signal},
    sync::Semaphore,
};

#[derive(Clone, Copy)]
struct Limits {
    connections: usize,
    /// How long a request may take to arrive.
    request: Duration,
    /// How long a page may leave its answer unread, for example while suspended.
    answer: Duration,
}
const LIMITS: Limits = Limits {
    // Browsers open up to six connections for one address.
    connections: 96,
    request: Duration::from_secs(10),
    answer: Duration::from_secs(30),
};
const HEADER_BYTES: usize = 32 * 1024;
/// The pause after the system cannot accept, for example without descriptors.
const ACCEPT_RETRY: Duration = Duration::from_millis(200);

pub(crate) async fn run<A: Api>(listener: TcpListener, shared: Arc<Shared<A>>) -> io::Result<()> {
    let stopped = async {
        let mut interrupt = signal(SignalKind::interrupt())?;
        let mut terminate = signal(SignalKind::terminate())?;
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
        io::Result::Ok(())
    };
    tokio::select! {
        () = accept(listener, shared, LIMITS) => Ok(()),
        stopped = stopped => stopped,
    }
}

async fn accept<A: Api>(listener: TcpListener, shared: Arc<Shared<A>>, limits: Limits) {
    let places = Arc::new(Semaphore::new(limits.connections));
    loop {
        let Ok(place) = Arc::clone(&places).acquire_owned().await else {
            return;
        };
        match listener.accept().await {
            Ok((stream, _)) => {
                let shared = Arc::clone(&shared);
                tokio::spawn(async move {
                    connection(stream, shared, limits).await;
                    drop(place);
                });
            }
            Err(error) => {
                tracing::warn!(name: "web.accept_failed",
                     error = &error as &(dyn std::error::Error + 'static), retry = true);
                tokio::time::sleep(ACCEPT_RETRY).await;
            }
        }
    }
}

async fn connection<A: Api>(stream: TcpStream, shared: Arc<Shared<A>>, limits: Limits) {
    let stream = TokioIo::new(WriteDeadline::new(stream, limits.answer));
    let service = service_fn(|request| routes::handle(Arc::clone(&shared), request));
    let served = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(limits.request)
        .max_buf_size(HEADER_BYTES)
        .serve_connection(stream, service)
        .await;
    // A page that closes mid-response is ordinary.
    if let Err(error) = served {
        tracing::debug!(name: "web.connection_ended",
             error = &error as &(dyn std::error::Error + 'static));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Asset, Neighbour, Refusal, Reply, Site, access::Access, assets::Assets};
    use hyper::{Request, body::Incoming};
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        time::Instant,
    };

    struct Nothing;
    impl Api for Nothing {
        fn answer(
            self: Arc<Self>,
            _: Vec<String>,
            _: Request<Incoming>,
        ) -> impl Future<Output = Reply> {
            std::future::ready(Err(Refusal::not_found()))
        }
    }
    const SITE: &Site = &Site {
        name: "Page",
        command: "page",
        warning: "",
        assets: &[Asset {
            path: "/index.html",
            kind: "text/html; charset=utf-8",
            body: b"<!doctype html>",
        }],
        neighbour: Neighbour {
            name: "Other",
            port: 0,
        },
    };

    #[tokio::test]
    async fn silent_connections_give_their_places_back() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let shared = Arc::new(Shared {
            site: SITE,
            access: Access::new(address.port()).unwrap(),
            assets: Assets::new(SITE.assets),
            api: Arc::new(Nothing),
        });
        let limits = Limits {
            connections: 2,
            request: Duration::from_millis(200),
            ..LIMITS
        };
        tokio::spawn(accept(listener, shared, limits));

        let start = Instant::now();
        let mut silent = Vec::new();
        for _ in 0..limits.connections {
            silent.push(TcpStream::connect(address).await.unwrap());
        }
        let mut page = TcpStream::connect(address).await.unwrap();
        let request = format!("GET / HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
        page.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        page.read_to_string(&mut answer).await.unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert!(start.elapsed() >= limits.request, "there was no limit");
    }
}
