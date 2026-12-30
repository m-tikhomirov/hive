//! Commands for this component.
use super::views;
use super::{
    AtomicBool, Command, Failure, HISTORY_ROWS, HistoryAttachment, Ordering, Outcome, Path,
    RETRY_LIMIT, Receiver, SyncSender, Update, Value, artifacts, backoff, call, read,
};
use crate::cli::observe::{self, Observation};

pub(super) struct Consumer<'a> {
    pub root: &'a Path,
    pub target: &'a str,
    pub pending: &'a Receiver<Command>,
    pub updates: &'a SyncSender<Update>,
    pub cancelled: &'a AtomicBool,
}
impl Consumer<'_> {
    pub(super) fn work(&self, mut deliver: impl FnMut(&str, &Value) -> Result<Value, Failure>) {
        let Self {
            root,
            target,
            pending,
            updates,
            cancelled,
        } = *self;
        while let Ok(command) = pending.recv() {
            let update = match command {
                Command::Write {
                    action,
                    id,
                    label,
                    request,
                } => Update::Done {
                    action,
                    label,
                    result: deliver(&id, &request).map(|reply| views::read(&reply)),
                },
                Command::History { .. } | Command::Usage { .. }
                    if cancelled.load(Ordering::Acquire) =>
                {
                    continue;
                }
                Command::History { before } => {
                    let request = observe::value(Observation::Attach {
                        target,
                        before: Some(before),
                        after: None,
                        limit: Some(HISTORY_ROWS),
                    });
                    Update::History(match read(root, &request) {
                        Outcome::Ok(mut reply) => {
                            artifacts::expand(
                                &mut reply,
                                &mut |request| read(root, request),
                                cancelled,
                            );
                            Ok(views::read::<HistoryAttachment>(&reply).events)
                        }
                        failure => Err(describe(failure)),
                    })
                }
                Command::Usage { auth } => {
                    let request = observe::value(Observation::Usage { auth: &auth });
                    let result = match read(root, &request) {
                        Outcome::Ok(reply) => {
                            Ok(views::read::<views::UsageReportsReply>(&reply).usage)
                        }
                        failure => Err(describe(failure)),
                    };
                    Update::Usage { auth, result }
                }
            };
            // Closing the view drops its command sender. Drain previously queued
            // writes even when their receipts can no longer be shown.
            let _ = updates.send(update);
        }
    }
}

pub(super) fn describe(outcome: Outcome) -> Failure {
    match outcome {
        Outcome::Failed { code, message, .. } => Failure::refused(code, message),
        Outcome::Ok(_) | Outcome::Transport => String::from("the daemon did not answer").into(),
    }
}

/// A refused request is shown; an unreachable daemon shows as disconnected.
pub(super) fn problem(outcome: Outcome) -> Update {
    match outcome {
        Outcome::Transport => Update::Disconnected,
        failure => Update::Problem(describe(failure)),
    }
}

pub(super) fn deliver(root: &Path, id: &str, request: &Value) -> Result<Value, Failure> {
    retry(
        id,
        request,
        |id| call(root, id, request),
        |attempt| std::thread::sleep(backoff(attempt)),
    )
}

/// Send one write, retrying transport failures with the same request ID, so a
/// write whose reply was lost is answered from the daemon's replay record.
pub(super) fn retry(
    id: &str,
    request: &Value,
    mut call: impl FnMut(&str) -> Outcome,
    mut wait: impl FnMut(u32),
) -> Result<Value, Failure> {
    use super::ErrorCode;
    let remote = remote_write(request);
    for attempt in 0..RETRY_LIMIT {
        match call(id) {
            Outcome::Ok(reply) => return Ok(reply),
            Outcome::Failed {
                code: ErrorCode::DaemonUnavailable,
                ..
            } if remote => wait(attempt),
            // A retry only occurs after an ambiguous attempt. Local failure
            // before looking up that attempt is not an owner refusal.
            Outcome::Failed {
                code:
                    code @ (ErrorCode::Database
                    | ErrorCode::StateIo
                    | ErrorCode::Internal
                    | ErrorCode::DaemonStopping
                    | ErrorCode::DaemonBusy
                    | ErrorCode::DaemonProtocol),
                ..
            } if remote && attempt > 0 => return Err(Failure::unconfirmed(id, code)),
            Outcome::Failed { code, message, .. } => {
                return Err(Failure::refused(code, message));
            }
            Outcome::Transport => wait(attempt),
        }
    }
    Err(Failure::exhausted(remote.then_some(id)))
}

pub(in crate::cli::attach) fn remote_write(request: &Value) -> bool {
    ["target", "approval_id"].iter().any(|field| {
        request
            .get(field)
            .and_then(Value::as_str)
            .is_some_and(|id| id.starts_with("dh1."))
    })
}
