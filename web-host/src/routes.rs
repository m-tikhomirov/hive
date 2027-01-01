//! What is the same for every page: its files and its name are public, and the
//! rest of its API is not.
use crate::{
    Api, Shared,
    neighbour::{INTRODUCTION, Introduction},
    reply::{self, Body, Refusal, Reply},
    request,
};
use hyper::{Request, Response, StatusCode, body::Incoming};
use serde::Deserialize;
use serde_json::json;
use std::{convert::Infallible, sync::Arc};

/// More than a sign-in with any key needs.
const SIGN_IN_BYTES: usize = 4096;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignIn {
    key: String,
}

pub(crate) async fn handle<A: Api>(
    shared: Arc<Shared<A>>,
    request: Request<Incoming>,
) -> Result<Response<Body>, Infallible> {
    let response = route(&shared, request)
        .await
        .unwrap_or_else(Refusal::into_response);
    Ok(reply::secured(response))
}

async fn route<A: Api>(shared: &Shared<A>, request: Request<Incoming>) -> Reply {
    let open_link = |status, code| {
        let message = format!("Open the link that {} printed.", shared.site.command);
        Refusal::new(status, code, &message)
    };
    let sign_in_required = || open_link(StatusCode::UNAUTHORIZED, "sign_in_required");
    if !shared.access.host_allowed(request.headers()) {
        return Err(open_link(StatusCode::MISDIRECTED_REQUEST, "wrong_host"));
    }
    let path = request.uri().path();
    let Some(api) = path.strip_prefix("/api/") else {
        return match request.method().as_str() {
            "GET" if path != "/api" => shared.assets.get(path, request.headers()),
            _ => Err(Refusal::not_found()),
        };
    };
    let segments: Vec<String> = api.split('/').map(str::to_owned).collect();
    if request.method() == "GET" && api == INTRODUCTION {
        let page = shared.site.name.to_owned();
        return Ok(reply::json(StatusCode::OK, &json!(Introduction { page })));
    }
    if request.method() == "POST" && api == "session" {
        let SignIn { key } = request::body(request, SIGN_IN_BYTES).await?;
        let key = shared.access.sign_in(&key).ok_or_else(sign_in_required)?;
        return Ok(reply::json(StatusCode::OK, &json!({ "key": key })));
    }
    if !shared.access.signed_in(request.headers()) {
        return Err(sign_in_required());
    }
    if request.method() == "GET" && api == "neighbour" {
        let found = shared.site.neighbour.find().await;
        return Ok(reply::json(StatusCode::OK, &json!(found)));
    }
    Arc::clone(&shared.api).answer(segments, request).await
}
