//! Response bodies, typed refusals and the headers every response carries.
use http_body_util::{BodyExt as _, Full, combinators::UnsyncBoxBody};
use hyper::{
    Response, StatusCode,
    body::Bytes,
    header::{self, HeaderName, HeaderValue},
};
use serde_json::{Value, json};
use std::convert::Infallible;

pub type Body = UnsyncBoxBody<Bytes, Infallible>;
pub type Reply = Result<Response<Body>, Refusal>;

/// Nothing loads from elsewhere, and no other page may frame this one. The
/// browser tests serve the page with the same policy.
const CONTENT_POLICY: &str = include_str!("content-policy.txt").trim_ascii();
const SECURITY: [(HeaderName, &str); 5] = [
    (header::CONTENT_SECURITY_POLICY, CONTENT_POLICY),
    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    (header::REFERRER_POLICY, "no-referrer"),
    (
        HeaderName::from_static("cross-origin-opener-policy"),
        "same-origin",
    ),
    (
        HeaderName::from_static("cross-origin-resource-policy"),
        "same-origin",
    ),
];

/// A request that did not succeed: its status, and an error with a code and a message.
#[derive(Debug)]
pub struct Refusal {
    status: StatusCode,
    reply: Value,
}

impl Refusal {
    pub fn new(status: StatusCode, code: &str, message: &str) -> Self {
        let reply = json!({"error": {"code": code, "message": message}});
        Self { status, reply }
    }

    pub fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", "There is nothing here.")
    }

    /// An error reply that already has its final shape.
    pub fn with(status: StatusCode, reply: Value) -> Self {
        Self { status, reply }
    }

    pub(crate) fn into_response(self) -> Response<Body> {
        json(self.status, &self.reply)
    }
}

/// An answer that nobody keeps.
pub fn json(status: StatusCode, value: &Value) -> Response<Body> {
    fresh(
        status,
        "application/json",
        Full::from(value.to_string()).boxed_unsync(),
    )
}

/// An answer that goes on, as one line of JSON after another.
pub fn stream(
    lines: impl hyper::body::Body<Data = Bytes, Error = Infallible> + Send + 'static,
) -> Response<Body> {
    fresh(StatusCode::OK, "application/x-ndjson", lines.boxed_unsync())
}

fn fresh(status: StatusCode, kind: &'static str, body: Body) -> Response<Body> {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    set(&mut response, header::CONTENT_TYPE, kind);
    set(&mut response, header::CACHE_CONTROL, "no-store");
    response
}

pub(crate) fn set(response: &mut Response<Body>, name: HeaderName, value: &'static str) {
    response
        .headers_mut()
        .insert(name, HeaderValue::from_static(value));
}

pub(crate) fn secured(mut response: Response<Body>) -> Response<Body> {
    for (name, value) in SECURITY {
        set(&mut response, name, value);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_response_is_locked_to_this_origin() {
        let response = secured(json(StatusCode::OK, &Value::Null));
        let policy = response.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap();
        assert!(policy.starts_with("default-src 'none'"));
        assert!(!policy.contains("unsafe"));
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    }
}
