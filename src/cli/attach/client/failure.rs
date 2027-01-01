//! Typed command failures retain codes until the view renders their message.
use crate::error::ErrorCode;
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::cli) struct Failure {
    pub code: Option<ErrorCode>,
    pub retry_id: Option<String>,
    message: String,
}
impl Failure {
    pub(in crate::cli) fn message(&self) -> &str {
        &self.message
    }
    pub(super) fn refused(code: ErrorCode, message: String) -> Self {
        Self {
            code: Some(code),
            retry_id: None,
            message,
        }
    }
    pub(in crate::cli::attach) fn unconfirmed(id: &str, code: ErrorCode) -> Self {
        Self {
            code: Some(code),
            retry_id: Some(id.to_owned()),
            message: "unconfirmed".into(),
        }
    }
    pub(in crate::cli::attach) fn retry_diagnostic(&self) -> Option<(&'static str, &'static str)> {
        self.retry_id.as_ref()?;
        let code = self.code?;
        let phase = if code == ErrorCode::DaemonUnavailable {
            "retry_exhausted"
        } else {
            "retry_failed"
        };
        Some((phase, code.as_str()))
    }
    pub(in crate::cli::attach) fn exhausted(remote: Option<&str>) -> Self {
        Self {
            code: Some(ErrorCode::DaemonUnavailable),
            retry_id: remote.map(str::to_owned),
            message: "the daemon did not answer; retry later".into(),
        }
    }
}
impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            code: None,
            retry_id: None,
            message,
        }
    }
}
impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(id) = &self.retry_id {
            if let Some(code) = self.code {
                write!(formatter, "{}: ", code.as_str())?;
            }
            write!(formatter, "unconfirmed. Retry with --request-id {id}")
        } else if let Some(code) = self.code {
            write!(formatter, "{}: {}", code.as_str(), self.message)
        } else {
            formatter.write_str(&self.message)
        }
    }
}
impl std::error::Error for Failure {}
