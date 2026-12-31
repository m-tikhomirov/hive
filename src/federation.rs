//! Opt-in direct federation. Only signed membership can enable a listener.
mod authority;
pub(crate) mod directory;
mod enrollment;
pub(crate) mod id;
pub(crate) mod knowledge;
pub(crate) mod mail;
pub(crate) mod operations;
mod retries;
pub(crate) use retries::Attempts;
#[cfg(test)]
mod tests;
mod transport;
use crate::error::{Error, Result};
use crate::state::{self, Lock};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use hive_setup_support::files;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
};

pub(crate) use authority::{Command, Signed};
pub(crate) use enrollment::{
    Installation, doctor_operator, enrollment_present, identity_directory, operator_only,
    plan_setup, replacement_source,
};
pub(crate) use transport::Mesh;
pub(crate) fn require_worker(root: &Path) -> Result<()> {
    if operator_only(root)? {
        return Err(denied());
    }
    Ok(())
}

pub(crate) fn invalid() -> Error {
    Error::invalid_request("Invalid Distributed Hive identity, membership or operation.")
}
fn damaged() -> Error {
    Error::unsafe_state(
        "Distributed Hive enrollment cannot be verified. Keep the original identity and state offline until reconciled.",
    )
}
pub(crate) fn requires_v3() -> Error {
    Error::incompatible_protocol(
        "This agent or directory operation requires Hive control protocol 3.",
    )
}
pub(crate) fn denied() -> Error {
    Error::invalid_request("Distributed Hive operation is not permitted by this node.")
}
fn encode(v: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec(v).map_err(|e| invalid().with_source(e))
}
fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    hive_input::decode::from_slice(bytes).map_err(|e| invalid().with_source(e))
}
fn binary(text: &str) -> Result<Vec<u8>> {
    B64.decode(text).map_err(|e| invalid().with_source(e))
}
fn save(path: &Path, value: &impl Serialize, replace: bool) -> Result<()> {
    files::write(path, &encode(value)?, replace).map_err(Error::state_io_from)
}
fn load<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = files::read(path)
        .map_err(Error::state_io_from)?
        .ok_or_else(damaged)?;
    parse_record(&bytes)
}
fn parse_record<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let doc = hive_input::decode::json_value(bytes).map_err(|e| invalid().with_source(e))?;
    match doc.get("format").and_then(Value::as_u64) {
        Some(1) => decode(bytes),
        Some(2..) => Err(crate::compatibility::newer()),
        _ => Err(damaged()),
    }
}
// This marker is durable before even a temporary copy of any secret exists.
// Attachment walks check it on the open directory, also before enrollment.
pub(crate) const PRIVATE_MARKER: &str = ".hive-federation-private";
// A trailing slash or /. can make symlink_metadata follow a directory link.
// Remove those components without resolving the selected entry or folding "..".
fn directory_argument(dir: &Path, bad: impl FnOnce() -> Error) -> Result<PathBuf> {
    let absolute = std::path::absolute(dir).map_err(|e| path_error(e, bad))?;
    Ok(absolute.components().collect())
}
fn path_error(e: std::io::Error, bad: impl FnOnce() -> Error) -> Error {
    if crate::os::input_path_error(&e) {
        bad().with_source(e)
    } else {
        Error::state_io_from(e)
    }
}
fn selected_path(e: Error, bad: impl FnOnce() -> Error) -> Error {
    if e.io_kind().is_some() && !e.is_input_path_error() {
        e
    } else {
        bad().with_source(e)
    }
}
fn prepare_private(dir: &Path, command: &'static str, field: &'static str) -> Result<Lock> {
    let bad = || {
        crate::cli::federation_input(
            command,
            field,
            hive_input::Code::InvalidPath,
            "a new or empty private directory",
        )
    };
    state::directory(dir).map_err(|e| selected_path(e, bad))?;
    check_empty(dir).map_err(|e| selected_path(e, bad))?;
    let guard = exclusive(dir)?;
    check_empty(dir).map_err(|e| selected_path(e, bad))?;
    let marker = dir.join(PRIVATE_MARKER);
    if !marker.try_exists().map_err(Error::state_io_from)? {
        files::write(&marker, b"private\n", false).map_err(Error::state_io_from)?;
    }
    state::check_path(&marker, false)?;
    Ok(guard)
}
fn check_empty(dir: &Path) -> Result<()> {
    for item in std::fs::read_dir(dir).map_err(Error::state_io_from)? {
        let entry = item.map_err(Error::state_io_from)?;
        match entry.file_name().to_str() {
            Some("lock") => state::check_path(&entry.path(), false)?,
            Some(PRIVATE_MARKER)
                if files::read(&entry.path())
                    .map_err(Error::state_io_from)?
                    .as_deref()
                    == Some(b"private\n") => {}
            _ => return Err(invalid()),
        }
    }
    Ok(())
}
fn exclusive(dir: &Path) -> Result<Lock> {
    state::check_path(dir, true)?;
    Lock::acquire(&dir.join("lock"))
}

pub(crate) fn run(root: &Path, cmd: &Command) -> Result<Value> {
    authority::command(root, cmd)
}
pub(crate) fn nodes(root: &Path) -> Result<Value> {
    enrollment::nodes(root)
}
