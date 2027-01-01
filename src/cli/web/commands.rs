//! What the page may ask of agents. Only these operations pass; the daemon
//! checks their values and remembers each ID, so a repeat is never a new write.
use crate::config::Sandbox;
use crate::runtime::domain::DeliveryMode;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Write {
    /// Chosen by the page and kept for every repeat of this action.
    pub id: uuid::Uuid,
    pub command: Command,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Command {
    Send {
        target: String,
        body: String,
        mode: DeliveryMode,
    },
    Interrupt {
        target: String,
    },
    Stop {
        target: String,
    },
    Resume {
        target: String,
    },
    Terminate {
        target: String,
    },
    SetName {
        target: String,
        name: String,
    },
    Respond {
        approval_id: String,
        action: Answer,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content: Option<Map<String, Value>>,
    },
    Spawn(Box<Spawn>),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Answer {
    Accept,
    Decline,
    Cancel,
}

/// On this computer an agent starts in `cwd`; on another one, in `project`.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Spawn {
    body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cwd: Option<std::path::PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    node: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    auth: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sandbox: Option<Sandbox>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::api::Request;
    use serde_json::json;

    fn write(command: &Value) -> serde_json::Result<Write> {
        let id = "8d2b0a4e-65a5-4a86-9a50-0c3f8f6c9b51";
        serde_json::from_value(json!({"id": id, "command": command}))
    }

    #[test]
    fn every_command_reaches_the_daemon_unchanged() {
        for command in [
            json!({"op": "send", "target": "a", "body": "b", "mode": "next-turn"}),
            json!({"op": "interrupt", "target": "a"}),
            json!({"op": "stop", "target": "a"}),
            json!({"op": "resume", "target": "a"}),
            json!({"op": "terminate", "target": "a"}),
            json!({"op": "set_name", "target": "a", "name": "n"}),
            json!({"op": "respond", "approval_id": "q", "action": "accept",
                   "content": {"when": "now"}}),
            json!({"op": "respond", "approval_id": "q", "action": "decline"}),
            json!({"op": "spawn", "body": "b", "role": "r", "cwd": "/w", "sandbox": "read-only"}),
            json!({"op": "spawn", "body": "b", "role": "r", "node": "n", "project": "p"}),
        ] {
            let request = crate::cli::api::value(write(&command).unwrap().command);
            assert_eq!(request, command);
            let parsed: Request = serde_json::from_value(request).unwrap();
            assert!(!matches!(parsed, Request::Unsupported), "{command}");
        }
    }

    #[test]
    fn other_operations_and_fields_are_refused() {
        for command in [
            json!({"op": "shutdown"}),
            json!({"op": "purge", "target": "a"}),
            json!({"op": "send", "target": "a", "body": "b", "mode": "next-turn",
                   "attachments": ["/etc/passwd"]}),
            json!({"op": "respond", "approval_id": "q", "action": "maybe"}),
            json!({"op": "spawn", "body": "b", "config": "x"}),
        ] {
            assert!(write(&command).is_err(), "{command}");
        }
        assert!(serde_json::from_value::<Write>(json!({"id": "1", "command": {}})).is_err());
    }
}
