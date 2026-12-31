//! Translate identity-bearing fields only. Never search or replace prompt text,
//! arbitrary tool payloads, provider handles or caller-supplied request IDs.
use super::*;
use crate::runtime::{Core, domain::Agent};

pub(super) fn invalid_identity(field: &str, kind: &str) -> crate::error::Error {
    let expected = match kind {
        "p" => "a qualified approval ID from hivectl approvals in this federation",
        "m" => "a qualified message ID from the sending node in this federation",
        "f" => "a qualified artifact ID from this federation",
        "j" => "a local join ID from this installation",
        _ => {
            "a complete dh1 or local agent ID from hivectl agents or federation lookup in this federation"
        }
    };
    Op::Control.error(hive_input::Code::InvalidValue, field, expected)
}

fn identity_fields(op: &str) -> &'static [(&'static str, &'static str)] {
    match op {
        "spawn" => &[("from_agent", "a")],
        "approvals" => &[("agent", "a")],
        "approval" | "respond" => &[("approval_id", "p")],
        "message_result" => &[("message_id", "m")],
        "tree" => &[("root", "a")],
        "agents" => &[("parent", "a")],
        "output" => &[("id", "f")],
        "send" | "terminate" | "complete" | "stop" | "resume" | "interrupt" | "purge"
        | "status" | "read" | "messages" | "live" | "attach" | "set_name" | "set_options"
        | "set_auth" => &[("target", "a")],
        _ => &[],
    }
}
impl Scope<'_> {
    pub(in crate::runtime) fn turn(&self, execution: &str, native: &str) -> Result<Option<String>> {
        let serial = self
            .db
            .query_row(
                "SELECT serial FROM dh_turn_names WHERE execution=?1 AND native=?2",
                params![execution, native],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .runtime()?;
        Ok(serial.map(|serial| {
            Id {
                federation: self.network.clone(),
                issuer: self.slot,
                kind: Kind::Turn,
                serial,
            }
            .to_string()
        }))
    }
    pub(in crate::runtime) fn qualified(&self, key: &str, kind: &str) -> Result<String> {
        if kind == "a"
            && let Some(join) = key.strip_prefix("join:")
        {
            return Ok(format!("join:{}", self.qualified(join, "j")?));
        }
        if key == "human" || key == "hive" || key == "system" || key.starts_with("dh1.") {
            return Ok(key.to_owned());
        }
        if kind != "j"
            && let Some((issuer,serial)) = self
                .db
                .query_row(
                    "SELECT issuer,serial FROM dh_ids WHERE kind=?1 AND local=?2 AND (issuer=?3 OR kind='m')",
                    params![kind, key, self.slot],
                    |r| Ok((r.get::<_,i64>(0)?,r.get::<_, i64>(1)?)),
                )
                .optional()
                .runtime()?
        {
            return Ok(Id {
                federation: self.network.clone(),
                kind: Kind::parse(kind)?,
                issuer,
                serial,
            }
            .to_string());
        }
        // Local-only references are never exported. A purged pre-enrollment
        // agent can be a historical parent without being a current target.
        if !crate::federation::id::canonical_uuid(key) {
            return Ok(key.to_owned());
        }
        Ok(format!(
            "local.{}.{}.{}.{}",
            self.network, self.slot, kind, key
        ))
    }
    pub(super) fn local(&self, key: &str, kind: &str) -> Result<String> {
        if let Some(local) =
            key.strip_prefix(&format!("local.{}.{}.{}.", self.network, self.slot, kind))
        {
            if !crate::federation::id::canonical_uuid(local)
                || self
                    .db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM dh_ids WHERE kind=?1 AND local=?2)",
                        params![kind, local],
                        |r| r.get::<_, bool>(0),
                    )
                    .runtime()?
            {
                return Err(invalid());
            }
            return Ok(local.to_owned());
        }
        let id = self.parse(key, Kind::parse(kind)?)?;
        if id.issuer != self.slot {
            return Err(denied());
        }
        self.db
            .query_row(
                "SELECT local FROM dh_ids WHERE issuer=?1 AND serial=?2 AND kind=?3",
                params![self.slot, id.serial, kind],
                |r| r.get(0),
            )
            .optional()
            .runtime()?
            .ok_or_else(|| {
                if kind == "a" {
                    crate::error::Error::unknown_agent("No agent has this ID.")
                } else {
                    invalid()
                }
            })
    }
    pub(super) fn requested(&self, key: &str, kind: Kind, field: &str) -> Result<Id> {
        self.parse(key, kind)
            .map_err(|e| invalid_identity(field, kind.code()).with_source(e))
    }
    pub(super) fn selected_local(&self, key: &str, kind: &str, field: &str) -> Result<String> {
        if let Some(tail) =
            key.strip_prefix(&format!("local.{}.{}.{}.", self.network, self.slot, kind))
        {
            if !crate::federation::id::canonical_uuid(tail) {
                return Err(invalid_identity(field, kind));
            }
        } else {
            if kind == "j" {
                return Err(invalid_identity(field, kind));
            }
            self.requested(key, Kind::parse(kind)?, field)?;
        }
        self.local(key, kind)
    }
    pub(in crate::runtime) fn input(&self, value: &mut Value, agent: bool) -> Result<()> {
        let Some(fields) = value.as_object_mut() else {
            return Err(invalid());
        };
        let op = fields
            .get("op")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if op == "batch"
            && let Some(items) = fields.get_mut("operations").and_then(Value::as_array_mut)
        {
            for (i, item) in items.iter_mut().enumerate() {
                if !matches!(item["op"].as_str(), Some("spawn" | "send" | "terminate")) {
                    continue; // the batch header validator owns unsupported operations
                }
                self.input(item, agent)
                    .map_err(|e| crate::runtime::api::batch::at_index(e, i))?;
            }
        }
        for &(field, kind) in identity_fields(&op) {
            let Some(Value::String(text)) = fields.get_mut(field) else {
                continue;
            };
            if field == "target" && agent && matches!(text.as_str(), "@parent" | "@child") {
                continue;
            }
            if op == "read" && field == "target" {
                if let Some(id) = text.strip_prefix("artifact:") {
                    *text = format!("artifact:{}", self.selected_local(id, "f", "/target")?);
                    continue;
                }
                if let Some(id) = text.strip_prefix("join:") {
                    *text = format!("join:{}", self.selected_local(id, "j", "/target")?);
                    continue;
                }
            }
            *text = self.selected_local(text, kind, &format!("/{field}"))?;
        }
        if op == "approvals"
            && let Some(Value::String(id)) = fields.get_mut("after").and_then(|v| v.get_mut("id"))
        {
            *id = self.selected_local(id, "p", "/after/id")?;
        }
        if op == "agents"
            && let Some(Value::String(id)) = fields
                .get_mut("stalled_after")
                .and_then(|v| v.get_mut("root_id"))
        {
            *id = self.selected_local(id, "a", "/stalled_after/root_id")?;
        }
        Ok(())
    }

    pub(in crate::runtime) fn output(&self, value: &mut Value, context: &str) -> Result<()> {
        self.project_record(value, context, None)
    }

    fn project_record(
        &self,
        value: &mut Value,
        context: &str,
        execution: Option<&str>,
    ) -> Result<()> {
        if let Value::Array(items) = value {
            for item in items {
                if let Value::String(key) = item {
                    let kind = match context {
                        "members" => "m",
                        "open_joins" => "j",
                        "branch_dependents" | "open_preview" | "selected_preview" => "a",
                        _ => continue,
                    };
                    *key = self.qualified(key, kind)?;
                } else {
                    self.project_record(item, context, execution)?;
                }
            }
        }
        let Some(fields) = value.as_object_mut() else {
            return Ok(());
        };
        // Some public shapes (notably a single approval and a join) are
        // unwrapped. Event IDs get their kind from the enclosing event tag.
        let context = if fields.contains_key("agent_id")
            && fields.contains_key("destructive")
            && fields.contains_key("created_at")
        {
            "approval"
        } else if fields.contains_key("bytes")
            && fields
                .get("read_target")
                .and_then(Value::as_str)
                .is_some_and(|s| s.starts_with("artifact:"))
        {
            "artifact"
        } else {
            context
        };
        let message_event = matches!(
            fields.get("type").and_then(Value::as_str),
            Some(
                "message_accepted"
                    | "redirect_accepted"
                    | "message_promoted"
                    | "message_schedule_failed"
            )
        );
        let branch_event = matches!(
            fields.get("type").and_then(Value::as_str),
            Some("branch_ready" | "branch_requested" | "branch_failed" | "branch_context_dropped")
        );
        self.project_cross_execution(fields, branch_event)?;
        // The inherited turn was handled with the branch owner's immutable
        // fork point above. Never try the child's execution for that turn.
        let inherited_field =
            context == "last_finished_turn" && fields.get("message").is_some_and(Value::is_null);
        let current = fields
            .get("execution_id")
            .or_else(|| fields.get("execution"))
            .or_else(|| fields.get("source_execution"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let execution = current.as_deref().or(execution);
        self.project_fields(
            fields,
            context,
            execution,
            (branch_event, message_event, inherited_field),
        )
    }
    fn project_cross_execution(
        &self,
        fields: &mut serde_json::Map<String, Value>,
        branch_event: bool,
    ) -> Result<()> {
        // Resolve cross-execution references before changing any local keys.
        if let Some(id) = fields.get("id").and_then(Value::as_str)
            && let Some(native) = fields.get("sender_turn_id").and_then(Value::as_str)
            && let Some(sender) = self
                .db
                .query_row(
                    "SELECT execution FROM dh_sent_turns WHERE message=?1",
                    [id],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .runtime()?
            && let Some(turn) = self.turn(&sender, native)?
        {
            fields.insert("sender_turn_id".into(), Value::String(turn));
        }
        let inherited = fields
            .get("last_finished_turn")
            .is_some_and(|v| v.is_object() && v["message"].is_null());
        let child = if branch_event {
            fields.get("agent_id").and_then(Value::as_str)
        } else if inherited || fields.get("branch").is_some_and(Value::is_object) {
            fields.get("id").and_then(Value::as_str)
        } else {
            None
        };
        if let Some(id) = child {
            let point = self
                .db
                .query_row(
                    "SELECT serial FROM dh_fork_points WHERE agent=?1",
                    [id],
                    |row| row.get::<_, i64>(0),
                )
                .optional()
                .runtime()?;
            for (section, key) in [
                ("branch", "source_turn"),
                ("data", "source_turn"),
                ("last_finished_turn", "turn"),
            ] {
                if section == "last_finished_turn" && !inherited {
                    continue;
                }
                if let Some(Value::String(turn)) =
                    fields.get_mut(section).and_then(|v| v.get_mut(key))
                {
                    if let Some(serial) = point {
                        *turn = Id {
                            federation: self.network.clone(),
                            issuer: self.slot,
                            kind: Kind::Turn,
                            serial,
                        }
                        .to_string();
                    } else if turn.starts_with("dh1.") {
                        turn.insert_str(0, "native:");
                    }
                }
            }
        }
        Ok(())
    }
    fn project_fields(
        &self,
        fields: &mut serde_json::Map<String, Value>,
        context: &str,
        execution: Option<&str>,
        (branch_event, message_event, inherited_field): (bool, bool, bool),
    ) -> Result<()> {
        let approval_page = fields.contains_key("approvals");
        for (name, field) in fields {
            match name.as_str() {
                "item" | "reply" | "raw" | "input_schema" | "params" | "arguments" | "payload"
                | "body" | "result" | "options" | "instructions" | "schema" | "answer"
                | "error" | "content" | "metadata" | "config" | "tool_input" | "mcp_servers"
                | "details" | "profile" | "native_permission" | "native_usage" | "values"
                | "sources" | "attachments" | "settings" | "environment" | "args" | "response" => {
                    continue;
                }
                _ => {}
            }
            if let Value::String(text) = field {
                let kind = match name.as_str() {
                    "turn" if inherited_field => continue,
                    "turn" | "turn_id" | "auth_cutoff_turn" => {
                        if let Some(execution) = execution
                            && let Some(turn) = self.turn(execution, text)?
                        {
                            *text = turn;
                        }
                        continue;
                    }
                    "read_target" | "result_read_target" => {
                        if let Some(id) = text.strip_prefix("artifact:") {
                            *text = format!("artifact:{}", self.qualified(id, "f")?);
                        } else if let Some(id) = text.strip_prefix("join:") {
                            *text = format!("join:{}", self.qualified(id, "j")?);
                        }
                        continue;
                    }
                    _ => match field_kind(name, context) {
                        Some(kind) => kind,
                        None => continue,
                    },
                };
                *text = self.qualified(text, kind)?;
            } else {
                let child = match name.as_str() {
                    "data" if branch_event => "branch",
                    "data" if message_event => "message",
                    "next_after" if approval_page => "approval",
                    _ => name,
                };
                self.project_record(field, child, execution)?;
            }
        }
        Ok(())
    }
}
fn field_kind(name: &str, context: &str) -> Option<&'static str> {
    Some(match name {
        "message" | "input" if context == "continuation" => "m",
        "source" if context == "branch" => "a",
        "agent_id"
        | "completion_pending_by"
        | "parent_id"
        | "agent"
        | "sender"
        | "recipient"
        | "root_id"
        | "target"
        | "branched_from_agent_id"
        | "requester"
        | "completed_by"
        | "by"
        | "owner_agent_id"
        | "source_agent_id" => "a",
        "message_id"
        | "input_message_id"
        | "startup_message_id"
        | "initial_message_id"
        | "original_message_id"
        | "interrupted_message_id"
        | "response_message"
        | "auth_cutoff_message" => "m",
        "message"
            if matches!(
                context,
                "last_attempted_turn" | "last_finished_turn" | "completion_pending"
            ) =>
        {
            "m"
        }
        "artifact_id" => "f",
        "execution_id" | "execution" | "source_execution" => "e",
        "id" if matches!(context, "artifact" | "artifacts") => "f",
        "approval_id" => "p",
        "join_id" => "j",
        "id" if matches!(context, "agent" | "agents" | "children" | "roots" | "nodes") => "a",
        "id" if matches!(context, "messages" | "message" | "input") => "m",
        "id" if matches!(context, "approval" | "approvals") => "p",
        _ => return None,
    })
}

pub(in crate::runtime) fn identity(core: &Core, agent: &Agent) -> Result<(String, Option<String>)> {
    if core.store().installation.is_none() || agent.tool_catalog.number() < 3 {
        return Ok((agent.id.clone(), agent.parent_id.clone()));
    }
    let scope = Scope::read(core.store().distributed())?;
    Ok((
        scope.qualified(&agent.id, "a")?,
        agent
            .parent_id
            .as_ref()
            .map(|s| scope.qualified(s, "a"))
            .transpose()?,
    ))
}
