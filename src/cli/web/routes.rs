//! What the page can ask for, answered with the daemon's own replies.
use super::{Shared, commands::Write, daemon, events};
use crate::cli::observe::{self, Observation};
use crate::runtime::api::{self, Request as Operation};
use hive_web_host::{Api, Refusal, Reply, body, invalid, json, query};
use hyper::{Request, StatusCode, body::Incoming};
use serde_json::json;
use std::sync::Arc;

/// A longest message, with every byte escaped.
const BODY_BYTES: usize = 6 * crate::limits::CONTROL_INPUT_BYTES + 4096;

impl Api for Shared {
    async fn answer(self: Arc<Self>, path: Vec<String>, request: Request<Incoming>) -> Reply {
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        let value = match (request.method().as_str(), path.as_slice()) {
            ("GET", ["session"]) => json!({
                "version": env!("CARGO_PKG_VERSION"),
                "directory": self.directory,
            }),
            ("GET", ["events"]) => {
                let agent = query(&request, "agent").map(identifier).transpose()?;
                return Ok(events::open(&self, agent.map(str::to_owned)));
            }
            ("GET", ["agents", agent, "history"]) => {
                let before = query(&request, "before")
                    .and_then(|before| before.parse().ok())
                    .ok_or_else(|| invalid("History needs a whole number in \"before\"."))?;
                daemon::history(&self, identifier(agent)?.to_owned(), before).await?
            }
            ("GET", ["approvals", approval]) => {
                let approval_id = identifier(approval)?;
                let request = observe::value(Observation::Approval { approval_id });
                daemon::read(&self, request).await?
            }
            ("GET", ["choices"]) => daemon::read(&self, api::value(Operation::Roles)).await?,
            ("GET", ["logins"]) => daemon::logins(&self).await?,
            ("POST", ["commands"]) => {
                let Write { id, command } = body(request, BODY_BYTES).await?;
                daemon::send(&self, id.to_string(), api::value(command)).await?
            }
            _ => return Err(Refusal::not_found()),
        };
        Ok(json(StatusCode::OK, &value))
    }
}

/// Agent and approval IDs need no escaping in an address.
fn identifier(value: &str) -> Result<&str, Refusal> {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_');
    let valid = (1..=256).contains(&value.len()) && value.bytes().all(plain);
    valid.then_some(value).ok_or_else(Refusal::not_found)
}
