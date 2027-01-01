//! The agent tree, followed once however many pages are open.
use super::events::line;
use crate::cli::tree_feed::{self, Feed};
use hyper::body::Bytes;
use serde::Serialize;
use serde_json::Value;
use std::{path::PathBuf, time::Duration};
use tokio::sync::watch;

/// The newest complete workspace line; a slow page skips the ones between.
pub(super) type Latest = watch::Receiver<Bytes>;

/// How long to wait after the daemon refuses the first read, for example
/// because it is an older version that is about to be replaced.
const REFUSED_RETRY: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Connection {
    Connecting,
    Live,
    /// The daemon has no room for another viewer.
    Waiting,
    Lost,
    Refused,
}

/// Everything a page needs to draw the workspace, whenever it joins.
#[derive(Serialize)]
#[serde(tag = "type", rename = "workspace")]
struct Workspace<'a> {
    connection: Connection,
    /// The last tree seen, also while the daemon is unreachable.
    tree: Option<&'a Value>,
    error: Option<&'a Value>,
}

pub(super) fn follow(root: PathBuf) -> Latest {
    let (latest, workspace) = watch::channel(line(&Workspace {
        connection: Connection::Connecting,
        tree: None,
        error: None,
    }));
    std::thread::spawn(move || {
        let mut tree = None;
        loop {
            tree_feed::follow(&root, None, |update| {
                publish(&latest, apply(update, &mut tree));
                true
            });
            // That ends only when its first read was refused.
            std::thread::sleep(REFUSED_RETRY);
        }
    });
    workspace
}

/// With other machines the daemon answers every second, usually with no news.
fn publish(latest: &watch::Sender<Bytes>, line: Bytes) {
    latest.send_if_modified(|shown| {
        let changed = *shown != line;
        *shown = line;
        changed
    });
}

fn apply(update: Feed, tree: &mut Option<Value>) -> Bytes {
    let mut error = None;
    let connection = match update {
        Feed::Tree(reply) => {
            *tree = Some(reply);
            Connection::Live
        }
        Feed::Waiting => Connection::Waiting,
        Feed::Disconnected => Connection::Lost,
        Feed::Refused(mut reply) => {
            error = Some(reply["error"].take());
            Connection::Refused
        }
    };
    line(&Workspace {
        connection,
        tree: tree.as_ref(),
        error: error.as_ref(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn shown(update: Feed, tree: &mut Option<Value>) -> Value {
        serde_json::from_slice(&apply(update, tree)).unwrap()
    }

    #[test]
    fn a_lost_daemon_keeps_the_last_tree_on_screen() {
        let mut tree = None;
        let agents = json!({"agents": [{"id": "a"}]});
        assert_eq!(
            shown(Feed::Disconnected, &mut tree),
            json!({"type": "workspace", "connection": "lost", "tree": null, "error": null})
        );
        assert_eq!(
            shown(Feed::Tree(agents.clone()), &mut tree),
            json!({"type": "workspace", "connection": "live", "tree": agents, "error": null})
        );
        assert_eq!(shown(Feed::Disconnected, &mut tree)["tree"], agents);
        assert_eq!(shown(Feed::Waiting, &mut tree)["connection"], "waiting");
    }

    #[test]
    fn pages_hear_only_about_changes() {
        let (latest, mut workspace) = watch::channel(Bytes::from_static(b"old"));
        publish(&latest, Bytes::from_static(b"old"));
        assert!(!workspace.has_changed().unwrap());
        publish(&latest, Bytes::from_static(b"new"));
        assert!(workspace.has_changed().unwrap());
        assert_eq!(*workspace.borrow_and_update(), "new");
    }

    #[test]
    fn a_refusal_carries_the_daemons_reason() {
        let reply = json!({"error": {"code": "incompatible_protocol", "message": "m"}});
        let frame = shown(Feed::Refused(reply.clone()), &mut None);
        assert_eq!(frame["connection"], "refused");
        assert_eq!(frame["error"], reply["error"]);
    }
}
