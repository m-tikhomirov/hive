//! What the page may ask of Comb. Only these pass; Comb checks their values.
use comb::{
    ErrorCode,
    page::Decision,
    search::{Mode, Search},
    service::Operation,
    store::List,
    values::{ContentHash, RequestId, Slug},
};
use comb_protocol::limits::{LINK_LIMIT_MAX, LIST_LIMIT_MAX};
use hyper::StatusCode;
use serde::Deserialize;

/// Results of one search.
const FOUND: usize = 30;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Question {
    Pages {},
    Page {
        slug: Slug,
    },
    Links {
        slug: Slug,
        incoming: bool,
        /// The last page of the links before these.
        #[serde(default)]
        after: Option<Slug>,
    },
    Search {
        query: String,
    },
    Problems {},
}

pub(super) fn list(after: Option<Slug>) -> Operation {
    Operation::List {
        request: List {
            after: after.map(Into::into),
            limit: Some(LIST_LIMIT_MAX),
            ..List::default()
        },
    }
}

pub(super) fn links(slug: Slug, incoming: bool, after: Option<Slug>) -> Operation {
    Operation::Links {
        slug,
        incoming,
        after: after.map(Into::into),
        limit: LINK_LIMIT_MAX,
    }
}

pub(super) fn search(query: String) -> Operation {
    Operation::Search {
        request: Search {
            query,
            limit: FOUND,
            ..Search::default()
        },
        mode: Mode::Hybrid,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Write {
    /// Chosen by the page and kept for every repeat of this action.
    id: RequestId,
    command: Command,
}

/// Each names the content it is about, so a page that changed meanwhile is
/// never reviewed or removed unread.
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Review {
        slug: Slug,
        hash: ContentHash,
    },
    Decide {
        slug: Slug,
        hash: ContentHash,
        decision: Decision,
        reason: String,
    },
    Remove {
        slug: Slug,
        hash: ContentHash,
    },
}

impl From<Write> for Operation {
    fn from(
        Write {
            id: request_id,
            command,
        }: Write,
    ) -> Self {
        match command {
            Command::Review { slug, hash } => Self::Promote {
                slug,
                expected_hash: hash,
                request_id,
                run: None,
            },
            Command::Decide {
                slug,
                hash,
                decision,
                reason,
            } => Self::Decide {
                slug,
                expected_hash: hash,
                decision,
                reason,
                request_id,
                run: None,
            },
            Command::Remove { slug, hash } => Self::Remove {
                slug,
                expected_hash: hash,
                request_id,
            },
        }
    }
}

/// From 500 on, the page repeats a write with the same ID, because nobody can
/// tell whether it happened.
pub(super) fn status(code: ErrorCode) -> StatusCode {
    match code {
        ErrorCode::NotFound | ErrorCode::ResultRemoved => StatusCode::NOT_FOUND,
        ErrorCode::Conflict | ErrorCode::RequestConflict | ErrorCode::ConsolidationConflict => {
            StatusCode::CONFLICT
        }
        ErrorCode::Input(_)
        | ErrorCode::InvalidArguments
        | ErrorCode::InvalidDecision
        | ErrorCode::InvalidOperation
        | ErrorCode::InvalidPage
        | ErrorCode::InvalidRequest
        | ErrorCode::InvalidRequestId
        | ErrorCode::InvalidSearch
        | ErrorCode::InvalidSlug
        | ErrorCode::PageLimit
        | ErrorCode::Forbidden => StatusCode::UNPROCESSABLE_ENTITY,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    }
}
