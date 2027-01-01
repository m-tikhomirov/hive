//! `comb web`: a local page for reading and reviewing what Comb knows.
mod requests;
mod standing;

use super::{Context, Exit, input, limits, runtime, target::Target};
use comb::{Result, error::value, service::Operation, store::Summary};
use comb_protocol::limits::LIST_LIMIT_MAX;
use hive_input::Code;
use hive_web_host::{Api, Neighbour, Refusal, Reply, Site, body, json};
use hyper::{Request, StatusCode, body::Incoming};
use requests::{Question, Write};
use serde_json::{Value, json};
use standing::Standings;
use std::{
    io::ErrorKind,
    net::TcpListener,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

/// "COMB" on a phone keypad.
const DEFAULT_PORT: u16 = 2662;
/// A reason of any allowed length, with every byte escaped.
const BODY_BYTES: usize = 64 * 1024;
/// A page with much to read leaves the root to others this often, for this long.
const TURN: Duration = Duration::from_millis(100);
const PAUSE: Duration = Duration::from_millis(15);

static SITE: Site = Site {
    name: "Comb",
    command: "comb web",
    warning: "Whoever has this link can read and review everything in this Comb, so keep it private.",
    assets: hive_web_host::assets! {
        "/../web/comb/bundle":
        "/index.html" => "text/html; charset=utf-8",
        "/assets/app.js" => "text/javascript; charset=utf-8",
        "/assets/app.css" => "text/css; charset=utf-8",
        "/assets/comb.svg" => "image/svg+xml",
        "/assets/figtree.woff2" => "font/woff2",
        "/assets/montserrat.woff2" => "font/woff2",
        "/assets/jetbrains-mono.woff2" => "font/woff2",
        "/assets/licenses.txt" => "text/plain; charset=utf-8",
    },
    neighbour: Neighbour {
        name: "Hive",
        port: 4483,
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

impl Web {
    /// Take the port while a wrong one can still be reported as input.
    pub(super) fn bind(&self) -> input::Result<TcpListener> {
        hive_web_host::bind(self.port).map_err(|cause| match cause.kind() {
            ErrorKind::AddrInUse | ErrorKind::PermissionDenied => {
                input::Context::new("web", "--port")
                    .invalid(Code::InvalidValue, "a port that is free, or 0")
                    .caused_by(comb::Error::from(cause))
            }
            _ => comb::Error::from(cause).into(),
        })
    }

    pub(super) fn run(&self, listener: TcpListener, context: &Context) -> Result<Exit> {
        let runtime = runtime()?;
        let page = Page {
            target: Target::new(context)?,
            turn: Mutex::new(Turn::default()),
            standings: Mutex::new(Standings::default()),
        };
        let served = runtime
            .block_on(async { hive_web_host::serve(&SITE, listener, !self.no_open, page).await });
        runtime.shutdown_timeout(limits::SHUTDOWN);
        served?;
        Ok(Exit::Silent)
    }
}

/// Answers the page with Comb's own replies.
struct Page {
    target: Target,
    /// Held while this process has the root open, which nobody can have twice.
    turn: Mutex<Turn>,
    standings: Mutex<Standings>,
}

/// Requests that follow each other closely leave no room for a command beside the page.
#[derive(Default)]
struct Turn {
    /// When the root was last free for long enough, and when it was last closed.
    began: Option<Instant>,
    ended: Option<Instant>,
}
impl Turn {
    fn take<T>(&mut self, work: impl FnOnce() -> T) -> T {
        let free = self.ended.is_none_or(|ended| ended.elapsed() >= PAUSE);
        let long = self.began.is_some_and(|began| began.elapsed() >= TURN);
        if !free && long {
            std::thread::sleep(PAUSE);
        }
        if free || long {
            self.began = Some(Instant::now());
        }
        let done = work();
        self.ended = Some(Instant::now());
        done
    }
}

impl Api for Page {
    async fn answer(self: Arc<Self>, path: Vec<String>, request: Request<Incoming>) -> Reply {
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        let value = match (request.method().as_str(), path.as_slice()) {
            ("GET", ["session"]) => json!({
                "version": env!("CARGO_PKG_VERSION"),
                "name": self.target.name(),
            }),
            ("POST", ["questions"]) => {
                let question: Question = body(request, BODY_BYTES).await?;
                self.ask(question).await.map_err(refusal)?
            }
            ("POST", ["commands"]) => {
                let write: Write = body(request, BODY_BYTES).await?;
                self.perform(write.into()).await.map_err(refusal)?
            }
            _ => return Err(Refusal::not_found()),
        };
        Ok(json(StatusCode::OK, &value))
    }
}

impl Page {
    async fn ask(self: Arc<Self>, question: Question) -> Result<Value> {
        match question {
            Question::Pages {} => self.list().await,
            Question::Page { slug } => {
                standing::opened(self.perform(Operation::Get { slug }).await?)
            }
            Question::Links {
                slug,
                incoming,
                after,
            } => self.perform(requests::links(slug, incoming, after)).await,
            Question::Search { query } => self.perform(requests::search(query)).await,
            Question::Problems {} => self.perform(Operation::Doctor).await,
        }
    }

    /// Every page. Reading many of them for the first time takes a few questions.
    async fn list(self: Arc<Self>) -> Result<Value> {
        let mut pages: Vec<Summary> = Vec::new();
        loop {
            let after = pages.last().map(|page| page.slug.clone());
            let reply = Arc::clone(&self).perform(requests::list(after)).await?;
            let more: Vec<Summary> = serde_json::from_value(reply)?;
            let complete = more.len() < LIST_LIMIT_MAX;
            pages.extend(more);
            if complete {
                break;
            }
        }
        let unread = self.standings().unread(&pages);
        let replies = Arc::clone(&self).read(&unread).await?;
        let mut standings = self.standings();
        for (page, reply) in unread.into_iter().zip(replies) {
            standings.learn(page, reply);
        }
        standings.list(pages)
    }

    fn standings(&self) -> MutexGuard<'_, Standings> {
        self.standings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Read as many of these pages as a turn has time for, in this order.
    async fn read(self: Arc<Self>, pages: &[Summary]) -> Result<Vec<Result<Value>>> {
        let start = Instant::now();
        let mut operations: Vec<_> = pages
            .iter()
            .map(|page| Operation::Get {
                slug: page.slug.clone(),
            })
            .collect();
        let mut replies = Vec::new();
        for operation in &operations {
            match self.target.serving(operation, limits::REQUEST).await {
                Ok(Some(reply)) => replies.push(Ok(reply)),
                Ok(None) => break,
                Err(error) => replies.push(Err(error)),
            }
            if start.elapsed() >= TURN {
                return Ok(replies);
            }
        }
        let rest = operations.split_off(replies.len());
        if !rest.is_empty() {
            let read = self.alone(move |target| target.offline_within(&rest, TURN));
            replies.extend(read.await?);
        }
        Ok(replies)
    }

    async fn perform(self: Arc<Self>, operation: Operation) -> Result<Value> {
        if let Some(reply) = self.target.serving(&operation, limits::REQUEST).await? {
            return Ok(reply);
        }
        self.alone(move |target| target.offline(&operation, None, limits::PAGE_OPENING))
            .await
    }

    /// Do something with the root once nobody else has it open.
    async fn alone<T: Send + 'static>(
        self: Arc<Self>,
        work: impl FnOnce(&Target) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        tokio::task::spawn_blocking(move || {
            let mut turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
            turn.take(|| work(&self.target))
        })
        .await
        .map_err(|cause| comb::Error::from(std::io::Error::other(cause)))?
    }
}

fn refusal(error: comb::Error) -> Refusal {
    error.log_diagnostic();
    let status = requests::status(error.code);
    let message = error.message.clone();
    match value(super::replies::failure(error)) {
        Ok(reply) => Refusal::with(status, reply),
        Err(_) => Refusal::new(status, "internal_error", &message),
    }
}
