//! `hivectl web`: a local page for watching and steering agents.
mod commands;
mod daemon;
mod events;
mod refusal;
mod routes;
mod workspace;

use super::{Cli, Error, Result, api};
use hive_web_host::{Neighbour, Site};
use std::{io::ErrorKind, net::TcpListener, path::Path, sync::Arc};
use tokio::sync::Semaphore;

/// "HIVE" on a phone keypad.
const DEFAULT_PORT: u16 = 4483;
/// Conversations followed at once; each holds one of the daemon's long-polls.
const MAX_CONVERSATIONS: usize = 12;

static SITE: Site = Site {
    name: "Hive",
    command: "hivectl web",
    warning: "This link controls your agents, so keep it private.",
    assets: hive_web_host::assets! {
        "/web/bundle":
        "/index.html" => "text/html; charset=utf-8",
        "/assets/app.js" => "text/javascript; charset=utf-8",
        "/assets/app.css" => "text/css; charset=utf-8",
        "/assets/hive.svg" => "image/svg+xml",
        "/assets/figtree.woff2" => "font/woff2",
        "/assets/montserrat.woff2" => "font/woff2",
        "/assets/jetbrains-mono.woff2" => "font/woff2",
        "/assets/licenses.txt" => "text/plain; charset=utf-8",
    },
    neighbour: Neighbour {
        name: "Comb",
        port: 2662,
    },
};

#[derive(clap::Args)]
pub(super) struct Web {
    /// Local port to listen on; 0 picks a free one.
    #[arg(long, default_value_t = DEFAULT_PORT)]
    port: u16,
    /// Print the link without opening a browser.
    #[arg(long)]
    no_open: bool,
}

/// What every request handler shares.
struct Shared {
    root: Arc<Path>,
    /// Where new agents start unless the page names another directory. Empty
    /// when its name is not text, so that the page asks for one.
    directory: String,
    workspace: workspace::Latest,
    conversations: Arc<Semaphore>,
}

pub(super) fn run(cli: &Cli, args: &Web) -> i32 {
    let served = cli
        .state_root()
        .and_then(|root| super::logging::run(|| serve(&root, args)));
    match served {
        Ok(()) => 0,
        Err(error) => {
            let human = super::parsing::human(&error);
            super::parsing::emit_failure_record(&api::value(api::ErrorResponse { error }), human)
        }
    }
}

fn serve(root: &Path, args: &Web) -> Result<()> {
    let listener = bind(args.port)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(Error::state_io_from)?;
    let directory = std::env::current_dir().map_err(Error::state_io_from)?;
    let shared = Shared {
        root: root.into(),
        directory: directory.into_os_string().into_string().unwrap_or_default(),
        workspace: workspace::follow(root.to_owned()),
        conversations: Arc::new(Semaphore::new(MAX_CONVERSATIONS)),
    };
    let served = runtime.block_on(hive_web_host::serve(&SITE, listener, !args.no_open, shared));
    // An outstanding daemon poll must not hold up Ctrl-C.
    runtime.shutdown_background();
    served.map_err(Error::state_io_from)
}

fn bind(port: u16) -> Result<TcpListener> {
    hive_web_host::bind(port).map_err(|cause| match cause.kind() {
        ErrorKind::AddrInUse => Error::invalid_option(
            "This port is already in use. Choose another with --port, or use --port 0.",
        )
        .with_source(cause),
        _ => Error::state_io_from(cause),
    })
}
