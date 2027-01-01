//! Where the local owner's requests go: to the serving process, or to the root
//! itself while nothing serves it.
use super::{Context, limits, plan::credential};
use comb::{
    Comb, ErrorCode, Result,
    embedding::Engine,
    service::{self, Operation, auth::Connection, auth::ConnectionExt as _},
};
use serde_json::Value;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

/// How often to look whether somebody else has closed the root.
const LOOK: Duration = Duration::from_millis(5);

pub(super) struct Target {
    root: PathBuf,
    pub(super) connection: Connection,
}

impl Target {
    pub(super) fn new(context: &Context) -> Result<Self> {
        let stored = comb::provision::settings(&context.comb)?;
        let socket = service::socket_path(
            &context.comb,
            context
                .socket
                .as_deref()
                .or_else(|| stored.as_ref().map(|s| s.socket.as_path())),
        )?;
        Ok(Self {
            root: context.comb.clone(),
            connection: Connection::human(&context.comb, socket)?,
        })
    }

    /// None when nothing serves this root, and the request was not sent.
    pub(super) async fn serving(
        &self,
        operation: &Operation,
        deadline: Duration,
    ) -> Result<Option<Value>> {
        service::client::try_call(&self.connection, operation, None, deadline).await
    }

    /// Open the root for one request. Only for a request that was not sent.
    pub(super) fn offline(
        &self,
        operation: &Operation,
        engine: Option<Engine>,
        patience: Duration,
    ) -> Result<Value> {
        service::offline(&mut self.open(patience)?, operation, engine)
    }

    /// Open the root once for as many of these as start `within` this time, but for at least
    /// one. Replies are in the same order.
    pub(super) fn offline_within(
        &self,
        operations: &[Operation],
        within: Duration,
    ) -> Result<Vec<Result<Value>>> {
        let mut comb = self.open(limits::PAGE_OPENING)?;
        let start = Instant::now();
        let mut replies = Vec::new();
        for operation in operations {
            replies.push(service::offline(&mut comb, operation, None));
            if start.elapsed() >= within {
                break;
            }
        }
        Ok(replies)
    }

    /// A command or a page beside this one has the root open for a moment at a time.
    fn open(&self, patience: Duration) -> Result<Comb> {
        tracing::debug!(name: "comb.offline_fallback", decision = "acquire_exclusive_writer");
        let start = Instant::now();
        let comb = loop {
            match Comb::open(&self.root) {
                Err(error) if error.code == ErrorCode::CombBusy && start.elapsed() < patience => {
                    std::thread::sleep(LOOK);
                }
                opened => break opened?,
            }
        };
        credential::check_identity(&comb, &self.connection)?;
        Ok(comb)
    }

    /// The name people gave the directory of this root.
    pub(super) fn name(&self) -> String {
        let root = std::fs::canonicalize(&self.root).unwrap_or_else(|_| self.root.clone());
        root.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}
