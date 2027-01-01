//! Serve a built-in page to the browser of the same computer.
//!
//! The server listens on the loopback address only. The page's own files are
//! public; its API needs the key from the printed link. Hive and Comb each
//! supply their page and answer its requests.
mod access;
mod assets;
mod browser;
mod neighbour;
mod reply;
mod request;
mod routes;
mod server;
mod write_deadline;

pub use assets::Asset;
pub use neighbour::Neighbour;
pub use reply::{Body, Refusal, Reply, json, stream};
pub use request::{body, invalid, query};

use access::Access;
use hyper::{Request, body::Incoming};
use std::{
    future::Future,
    io,
    net::{Ipv4Addr, TcpListener},
    sync::Arc,
};

/// The page, and what people call it.
pub struct Site {
    pub name: &'static str,
    /// The command that serves it and prints its link.
    pub command: &'static str,
    /// What somebody with the link can do, for the person who gets it.
    pub warning: &'static str,
    pub assets: &'static [Asset],
    pub neighbour: Neighbour,
}

/// What the page can read and change.
pub trait Api: Send + Sync + 'static {
    /// Answer a request below `/api/` from somebody who holds the key. `path`
    /// has the segments after `api`.
    fn answer(
        self: Arc<Self>,
        path: Vec<String>,
        request: Request<Incoming>,
    ) -> impl Future<Output = Reply> + Send;
}

struct Shared<A> {
    site: &'static Site,
    access: Access,
    assets: assets::Assets,
    api: Arc<A>,
}

/// Take a port of this computer; 0 takes a free one.
pub fn bind(port: u16) -> io::Result<TcpListener> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// Print the page's link, `open` it in a browser as well, and serve it until
/// the command is told to stop.
pub async fn serve(
    site: &'static Site,
    listener: TcpListener,
    open: bool,
    api: impl Api,
) -> io::Result<()> {
    let access = Access::new(listener.local_addr()?.port())?;
    println!("{} is open at {}", site.name, access.link());
    println!("{} Ctrl-C closes the page.", site.warning);
    let shared = Arc::new(Shared {
        site,
        access,
        assets: assets::Assets::new(site.assets),
        api: Arc::new(api),
    });
    let listener = tokio::net::TcpListener::from_std(listener)?;
    let mut serving = std::pin::pin!(server::run(listener, Arc::clone(&shared)));
    if open {
        let (link, lifetime) = shared.access.opening_link()?;
        tokio::select! {
            served = &mut serving => return served,
            () = browser::open(site.name, &link, lifetime) => {}
        }
    }
    serving.await
}
