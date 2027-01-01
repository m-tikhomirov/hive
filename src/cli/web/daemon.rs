//! Requests to the daemon from asynchronous handlers.
use super::{Shared, refusal};
use crate::cli::attach::client;
use crate::{
    error::Error,
    runtime::{
        self,
        api::{self, DaemonReply, Request},
    },
};
use hive_web_host::Refusal;
use serde_json::{Value, json};
use std::sync::{Arc, atomic::AtomicBool};

/// Send a request once. The page repeats an unconfirmed write with its own ID.
pub(super) async fn send(shared: &Shared, id: String, request: Value) -> Result<Value, Refusal> {
    let root = Arc::clone(&shared.root);
    let reply = blocking(move || runtime::client(&root, &id, request)).await??;
    match DaemonReply::new(&reply)?.error_code() {
        Some(code) => Err(refusal::daemon(code, reply)),
        None => Ok(reply),
    }
}

pub(super) async fn read(shared: &Shared, request: Value) -> Result<Value, Refusal> {
    send(shared, uuid::Uuid::new_v4().to_string(), request).await
}

/// The events before `before`, with large messages loaded.
pub(super) async fn history(shared: &Shared, agent: String, before: u64) -> Result<Value, Refusal> {
    let root = Arc::clone(&shared.root);
    let page = blocking(move || client::history(&root, &agent, before, &AtomicBool::new(false)));
    Ok(page.await??)
}

/// Logins, their pools and what each last reported about its limits.
pub(super) async fn logins(shared: &Shared) -> Result<Value, Refusal> {
    let (mut choices, groups, usage) = tokio::try_join!(
        read(shared, api::value(Request::Roles)),
        read(shared, api::value(Request::AuthGroups)),
        read(
            shared,
            api::value(Request::Usage(api::UsageArgs::default()))
        ),
    )?;
    let mut profiles = choices["profiles"].take();
    for profile in profiles.as_array_mut().into_iter().flatten() {
        let auth = profile["name"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
            .into();
        let request = Request::AuthAvailability(api::AuthArgs { auth });
        profile["availability"] = read(shared, api::value(request)).await?["availability"].take();
    }
    Ok(json!({
        "profiles": profiles,
        "groups": groups["groups"],
        "usage": usage["usage"],
    }))
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Refusal> {
    let finished = tokio::task::spawn_blocking(work).await;
    finished.map_err(|cause| {
        Error::internal_error("The request did not finish.")
            .with_source(cause)
            .into()
    })
}
