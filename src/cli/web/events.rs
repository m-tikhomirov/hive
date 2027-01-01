//! One stream per page: the workspace, and the conversation it has open, as
//! JSON lines. Blank lines show that a quiet stream is still alive.
use super::Shared;
use crate::cli::attach::client::{self, Failure, Update};
use crate::error::ErrorCode;
use hive_web_host::Body;
use hyper::{
    Response,
    body::{Bytes, Frame as BodyFrame},
};
use serde::Serialize;
use serde_json::Value;
use std::{
    convert::Infallible,
    pin::Pin,
    sync::{Arc, mpsc::Receiver},
    task::{Context, Poll},
    time::Duration,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};

/// Lines queued for a page before its followers wait for it to catch up.
const LINE_SLOTS: usize = 64;
const HEARTBEAT: Duration = Duration::from_secs(15);
/// Shorter than a terminal view's poll: people leave pages quickly, and the
/// daemon's slot is only free once the outstanding poll returns.
const LONG_POLL_MS: u64 = 5_000;

/// News about one agent's conversation.
#[derive(Serialize)]
struct About<'a> {
    agent: &'a str,
    #[serde(flatten)]
    news: News,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum News {
    /// The newest history page; replaces whatever the page had.
    Snapshot {
        attach: Value,
    },
    /// The agent's state and the events after the ones already sent.
    Refresh {
        attach: Value,
    },
    Live {
        items: Vec<Value>,
    },
    /// Streamed text so far is incomplete; finished events follow.
    Resync,
    Approval {
        approval: Value,
    },
    /// Whether too many conversations are open to follow this one yet.
    Waiting {
        waiting: bool,
    },
    Lost,
    /// The agent no longer exists.
    Purged,
    Problem {
        error: Problem,
    },
    Refused {
        error: Value,
    },
}

#[derive(Serialize)]
struct Problem {
    code: &'static str,
    message: String,
}
impl From<Failure> for Problem {
    fn from(failure: Failure) -> Self {
        Self {
            code: failure.code.unwrap_or(ErrorCode::Internal).as_str(),
            message: failure.message().to_owned(),
        }
    }
}

impl News {
    /// `None` for updates that only answer a terminal view's own commands, and
    /// for children, which the workspace already shows.
    fn from_update(update: Update) -> Option<Self> {
        Some(match update {
            Update::Snapshot(attach) => Self::Snapshot { attach },
            Update::Refresh(attach) => Self::Refresh { attach },
            Update::Live(items) => Self::Live { items },
            Update::Resync => Self::Resync,
            Update::Approval(approval) => Self::Approval { approval },
            Update::Waiting(waiting) => Self::Waiting { waiting },
            Update::Disconnected => Self::Lost,
            Update::Purged => Self::Purged,
            Update::Problem(failure) => Self::Problem {
                error: failure.into(),
            },
            Update::Refused(mut reply) => Self::Refused {
                error: reply["error"].take(),
            },
            Update::Children(_)
            | Update::History(_)
            | Update::Usage { .. }
            | Update::Done { .. } => return None,
        })
    }
}

pub(super) fn line(value: &impl Serialize) -> Bytes {
    let mut text = crate::api::json_text(value);
    text.push('\n');
    text.into()
}

/// The response body; dropping it ends everything that feeds it.
pub(super) struct Stream(mpsc::Receiver<Bytes>);
impl hyper::body::Body for Stream {
    type Data = Bytes;
    type Error = Infallible;
    fn poll_frame(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<BodyFrame<Bytes>, Infallible>>> {
        let received = self.get_mut().0.poll_recv(context);
        received.map(|line| line.map(|line| Ok(BodyFrame::data(line))))
    }
}

pub(super) fn open(shared: &Arc<Shared>, agent: Option<String>) -> Response<Body> {
    let (lines, body) = mpsc::channel(LINE_SLOTS);
    if let Some(agent) = agent {
        tokio::spawn(converse(Arc::clone(shared), agent, lines.clone()));
    }
    tokio::spawn(watch_workspace(shared.workspace.clone(), lines));
    hive_web_host::stream(Stream(body))
}

async fn watch_workspace(mut workspace: super::workspace::Latest, lines: mpsc::Sender<Bytes>) {
    workspace.mark_changed();
    let mut heartbeat = tokio::time::interval(HEARTBEAT);
    loop {
        let line = tokio::select! {
            () = lines.closed() => return,
            changed = workspace.changed() => match changed {
                Ok(()) => workspace.borrow_and_update().clone(),
                Err(_) => return,
            },
            _ = heartbeat.tick() => Bytes::from_static(b"\n"),
        };
        if lines.send(line).await.is_err() {
            return;
        }
    }
}

async fn converse(shared: Arc<Shared>, agent: String, lines: mpsc::Sender<Bytes>) {
    let Some(slot) = slot(&shared.conversations, &agent, &lines).await else {
        return;
    };
    let (updates, subscription) =
        client::watch(shared.root.to_path_buf(), agent.clone(), LONG_POLL_MS);
    let relayed = lines.clone();
    std::thread::spawn(move || relay(&updates, &agent, &relayed, slot));
    lines.closed().await;
    drop(subscription);
}

/// A place among the followed conversations, once there is one.
async fn slot(
    slots: &Arc<Semaphore>,
    agent: &str,
    lines: &mpsc::Sender<Bytes>,
) -> Option<OwnedSemaphorePermit> {
    if let Ok(slot) = Arc::clone(slots).try_acquire_owned() {
        return Some(slot);
    }
    let tell = |waiting| {
        let news = News::Waiting { waiting };
        lines.send(line(&About { agent, news }))
    };
    tell(true).await.ok()?;
    let slot = tokio::select! {
        () = lines.closed() => return None,
        slot = Arc::clone(slots).acquire_owned() => slot.ok()?,
    };
    // From here on, anything that keeps it from opening has another reason.
    tell(false).await.ok()?;
    Some(slot)
}

/// Pass updates on until the follower ends. Its slot is held until then, so
/// closed pages still count while their last daemon poll is outstanding.
fn relay(
    updates: &Receiver<Update>,
    agent: &str,
    lines: &mpsc::Sender<Bytes>,
    slot: OwnedSemaphorePermit,
) {
    for update in updates {
        if let Some(news) = News::from_update(update) {
            // A closed page still drains its follower.
            let _ = lines.blocking_send(line(&About { agent, news }));
        }
    }
    drop(slot);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sent(update: Update) -> Option<Value> {
        let news = News::from_update(update)?;
        Some(serde_json::from_slice(&line(&About { agent: "a", news })).unwrap())
    }

    #[test]
    fn updates_become_lines_named_after_their_agent() {
        let attach = json!({"agent": {"id": "a"}});
        for (update, expected) in [
            (
                Update::Snapshot(attach.clone()),
                json!({"type": "snapshot", "agent": "a", "attach": attach}),
            ),
            (Update::Resync, json!({"type": "resync", "agent": "a"})),
            (Update::Disconnected, json!({"type": "lost", "agent": "a"})),
            (
                Update::Waiting(true),
                json!({"type": "waiting", "agent": "a", "waiting": true}),
            ),
            (
                Update::Refused(json!({"error": {"code": "unknown_agent", "message": "m"}})),
                json!({"type": "refused", "agent": "a",
                       "error": {"code": "unknown_agent", "message": "m"}}),
            ),
            (
                Update::Problem(String::from("odd").into()),
                json!({"type": "problem", "agent": "a",
                       "error": {"code": "internal_error", "message": "odd"}}),
            ),
        ] {
            assert_eq!(sent(update), Some(expected));
        }
        assert_eq!(sent(Update::Children(vec![attach])), None);
    }

    #[tokio::test]
    async fn one_conversation_too_many_waits_until_another_closes() {
        let slots = Arc::new(Semaphore::new(1));
        let (lines, mut body) = mpsc::channel(4);
        let first = slot(&slots, "a", &lines).await.unwrap();
        assert!(body.try_recv().is_err(), "the first does not wait");
        let waiting = tokio::spawn({
            let slots = Arc::clone(&slots);
            async move { slot(&slots, "b", &lines).await.is_some() }
        });
        let mut told =
            async || -> Value { serde_json::from_slice(&body.recv().await.unwrap()).unwrap() };
        let line = |waiting| json!({"type": "waiting", "agent": "b", "waiting": waiting});
        assert_eq!(told().await, line(true));
        drop(first);
        assert!(waiting.await.unwrap());
        assert_eq!(told().await, line(false));
    }

    #[tokio::test]
    async fn a_page_that_closes_stops_waiting() {
        let slots = Arc::new(Semaphore::new(0));
        let (lines, body) = mpsc::channel(4);
        drop(body);
        assert!(slot(&slots, "a", &lines).await.is_none());
    }

    #[tokio::test]
    async fn a_page_that_joins_late_starts_with_the_current_workspace() {
        let (latest, workspace) = tokio::sync::watch::channel(Bytes::from_static(b"old\n"));
        latest.send_replace(Bytes::from_static(b"current\n"));
        let (lines, mut body) = mpsc::channel(4);
        let watching = tokio::spawn(watch_workspace(workspace, lines));
        let mut received = Vec::new();
        while !received.iter().any(|line| line == "current\n") {
            received.push(body.recv().await.unwrap());
        }
        assert!(received.iter().all(|line| line != "old\n"), "{received:?}");
        drop(body);
        watching.await.unwrap();
    }
}
