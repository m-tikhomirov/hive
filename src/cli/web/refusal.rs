//! Errors of the daemon, as answers to the page.
use crate::cli::{api, attach::client::Failure};
use crate::error::{Error, ErrorCode};
use hive_web_host::Refusal;
use hyper::StatusCode;
use serde_json::Value;

/// The daemon's own error reply, with its field and examples.
pub(super) fn daemon(code: ErrorCode, reply: Value) -> Refusal {
    Refusal::with(status(code), reply)
}

impl From<Error> for Refusal {
    fn from(error: Error) -> Self {
        daemon(error.kind(), api::value(api::ErrorResponse { error }))
    }
}

impl From<Failure> for Refusal {
    fn from(failure: Failure) -> Self {
        // Without a code the daemon gave no answer at all.
        let code = failure.code.unwrap_or(ErrorCode::DaemonUnavailable);
        Self::new(status(code), code.as_str(), failure.message())
    }
}

/// 503 leaves a write unconfirmed: the page repeats it with the same ID.
fn status(code: ErrorCode) -> StatusCode {
    match code {
        ErrorCode::Input(_)
        | ErrorCode::InvalidPath
        | ErrorCode::InvalidCwd
        | ErrorCode::InvalidRequest => StatusCode::UNPROCESSABLE_ENTITY,
        ErrorCode::UnknownAgent
        | ErrorCode::UnknownApproval
        | ErrorCode::UnknownArtifact
        | ErrorCode::AgentPurged => StatusCode::NOT_FOUND,
        ErrorCode::DaemonUnavailable | ErrorCode::WatchCapacity => StatusCode::SERVICE_UNAVAILABLE,
        code if code.leaves_write_unconfirmed() => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::CONFLICT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_is_unconfirmed_only_when_nobody_can_tell() {
        for (code, expected) in [
            (ErrorCode::UnknownAgent, 404),
            (ErrorCode::Input(hive_input::Code::InvalidValue), 422),
            (ErrorCode::InvalidPath, 422),
            (ErrorCode::ApprovalClosed, 409),
            (ErrorCode::DaemonStopping, 503),
            (ErrorCode::Database, 503),
            (ErrorCode::DaemonUnavailable, 503),
        ] {
            assert_eq!(status(code).as_u16(), expected, "{}", code.as_str());
        }
    }
}
