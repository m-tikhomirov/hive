//! Keep trusted owner data unchanged. Qualify identities separately so callers
//! can use the original Markdown, hashes and claims for a subsequent edit.
use super::{Call, Id, Kind, Outcome, Result as HiveResult, Right, Scope, Shared, Value, json};
use comb_protocol::values::{ContentHash, RequestId, Slug};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

fn agents(raw: &Value, ids: &mut BTreeSet<String>) {
    match raw {
        Value::Object(fields) => {
            if raw["kind"] == "agent"
                && let Some(id) = raw["id"].as_str()
            {
                ids.insert(id.to_owned());
            }
            for child in fields.values() {
                agents(child, ids);
            }
        }
        Value::Array(rows) => {
            for child in rows {
                agents(child, ids);
            }
        }
        _ => {}
    }
}
fn qualify(scope: &Scope<'_>, ids: BTreeSet<String>) -> HiveResult<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    for id in ids {
        let target = if crate::federation::id::canonical_uuid(&id) {
            scope.qualified(&id, "a")?
        } else if id.starts_with("dh1.") {
            id.clone()
        } else {
            continue;
        };
        if let Ok(author) = target.parse::<Id>()
            && author.kind == Kind::Agent
            && author.federation == scope.network
        {
            map.insert(id, target);
        }
    }
    Ok(map)
}
pub(super) async fn read(
    hub: &Shared,
    peer: i64,
    call: &Call,
    outcome: Outcome,
) -> HiveResult<Outcome> {
    let Outcome::Success { value: raw } = outcome else {
        return Ok(outcome);
    };
    let bytes = crate::runtime::api::encoded_len(&raw);
    if bytes > super::MAX_REPLY {
        return Ok(Failure::Oversized(bytes).report(peer, false, "projection"));
    }
    let mut ids = BTreeSet::new();
    if call.right == Right::Get {
        agents(&raw, &mut ids);
    }
    let authors = if ids.is_empty() {
        BTreeMap::new()
    } else {
        hub.peer_reader()?
            .directory(move |q| qualify(&Scope::read(q.distributed())?, ids))
            .await?
    };
    let mut value =
        json!({"comb_id":call.comb_id,"node_slot":call.comb_id.issuer,"authors":authors});
    value["result"] = raw;
    Ok(check_reply(
        peer,
        "projection",
        call,
        Outcome::Success { value },
    ))
}
fn native_read(call: &Call, v: &Value) -> bool {
    let raw = &v["result"];
    if v["node_slot"] != call.comb_id.issuer
        || !v["authors"].as_object().is_some_and(|m| {
            m.values().all(|a| {
                a.as_str()
                    .and_then(|s| s.parse::<Id>().ok())
                    .is_some_and(|id| {
                        id.kind == Kind::Agent && id.federation == call.comb_id.federation
                    })
            })
        })
    {
        return false;
    }
    match call.right {
        Right::Get => {
            raw["slug"] == call.arguments["slug"]
                && raw["markdown"].is_string()
                && raw["hash"]
                    .as_str()
                    .is_some_and(|s| s.parse::<ContentHash>().is_ok())
                && raw["page"]["timeline"].is_array()
        }
        Right::Graph | Right::List => raw.is_array(),
        Right::GraphQuery => {
            raw["nodes"].is_array() && raw["relations"].is_array() && raw["complete"].is_boolean()
        }
        Right::Search => {
            raw["results"].is_array()
                && (call.arguments.get("graph").is_none_or(Value::is_null)
                    || raw["graph"].is_object())
        }
        Right::Links | Right::Backlinks => {
            raw["references"].is_array()
                && raw["slug"] == call.arguments["slug"]
                && raw["incoming"] == (call.right == Right::Backlinks)
        }
        _ => false,
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mutation {
    slug: Slug,
    hash: ContentHash,
    request_id: RequestId,
    replayed: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Consolidated {
    request_id: RequestId,
    #[serde(deserialize_with = "hive_input::decode::object")]
    note: Mutation,
    #[serde(deserialize_with = "hive_input::decode::object")]
    target: Mutation,
}

fn verify_pair(call: &Call, value: &Value) -> Result<(), Failure> {
    let pair: Consolidated = hive_input::decode::object(value).map_err(Failure::Receipt)?;
    let operation = call.operation.as_ref().ok_or(Failure::Malformed)?;
    let note_id = pair
        .request_id
        .consolidation_source()
        .map_err(Failure::Identity)?;
    if pair.request_id.as_str() != operation.to_string()
        || pair.target.request_id != pair.request_id
        || pair.note.request_id != note_id
        || pair.target.replayed != pair.note.replayed
        || json!(pair.target.slug) != call.arguments["target"]
        || json!(pair.note.slug) != call.arguments["note"]
    {
        return Err(Failure::Malformed);
    }
    Ok(())
}

enum Failure {
    Identity(comb_protocol::Error),
    Malformed,
    Receipt(serde_json::Error),
    Oversized(usize),
}

fn present(call: &Call, raw: &Value) -> Result<Outcome, Failure> {
    let store = &call.comb_id;
    let mut value = json!({"comb_id":store});
    if call.right == Right::Consolidate {
        value["receipts"] = raw.clone();
        value["operation_id"] = json!(call.operation);
        validate(call, &value)?;
        return Ok(Outcome::Success { value });
    }
    let receipt: Mutation = hive_input::decode::object(raw).map_err(Failure::Receipt)?;
    let operation = call.operation.as_ref().ok_or(Failure::Malformed)?;
    if receipt.request_id.as_str() != operation.to_string() {
        return Err(Failure::Malformed);
    }
    value["slug"] = json!(receipt.slug);
    value["hash"] = json!(receipt.hash);
    value["replayed"] = json!(receipt.replayed);
    value["operation_id"] = json!(operation);

    validate(call, &value)?;
    Ok(Outcome::Success { value })
}

fn validate(call: &Call, value: &Value) -> Result<(), Failure> {
    if value["comb_id"] != json!(call.comb_id) {
        return Err(Failure::Malformed);
    }
    let valid = if call.right == Right::Consolidate {
        verify_pair(call, &value["receipts"])?;
        value["operation_id"] == json!(call.operation)
            && value.as_object().is_some_and(|fields| fields.len() == 3)
    } else if call.right.writes() {
        value["slug"]
            .as_str()
            .is_some_and(|s| s.parse::<Slug>().is_ok())
            && (call.right == Right::Capture || value["slug"] == call.arguments["slug"])
            && value["hash"]
                .as_str()
                .is_some_and(|s| s.parse::<ContentHash>().is_ok())
            && value.as_object().is_some_and(|fields| fields.len() == 5)
            && value["replayed"].is_boolean()
            && call.operation.is_some()
            && value["operation_id"] == json!(call.operation)
    } else {
        native_read(call, value)
    };
    if valid {
        Ok(())
    } else {
        Err(Failure::Malformed)
    }
}
impl Failure {
    fn report(self, peer: i64, writes: bool, phase: &'static str) -> Outcome {
        let (code, bytes, outcome) = match self {
            Self::Malformed => ("malformed", 0, Outcome::Unavailable),
            Self::Identity(error) => {
                tracing::warn!(name:"federation.comb_receipt_invalid",peer_slot=peer,
                    phase=phase,error=&error as &(dyn std::error::Error+'static),decision="uncertain");
                return Outcome::Uncertain;
            }
            Self::Receipt(error) => {
                tracing::warn!(name:"federation.comb_receipt_invalid",peer_slot=peer,
                    phase=phase,error=&error as &(dyn std::error::Error+'static),decision="uncertain");
                return Outcome::Uncertain;
            }
            Self::Oversized(n) => ("result_too_large", n, Outcome::ResultTooLarge),
        };
        tracing::warn!(name:"federation.comb_projection_failed",peer_slot=peer,phase=phase,
            code=code,bytes=bytes,decision=if writes {"uncertain"} else {"reject_result"});
        if writes { Outcome::Uncertain } else { outcome }
    }
}
pub(super) fn project(peer: i64, call: &Call, raw: &Value) -> Outcome {
    present(call, raw).unwrap_or_else(|e| e.report(peer, call.right.writes(), "projection"))
}
pub(super) fn received(call: &Call, outcome: Outcome) -> Outcome {
    check_reply(call.comb_id.issuer, "peer_reply", call, outcome)
}
fn check_reply(peer: i64, phase: &'static str, call: &Call, outcome: Outcome) -> Outcome {
    let bytes =
        crate::runtime::api::encoded_len(&(u64::MAX, super::Answer::Knowledge(outcome.clone())));
    if bytes > super::MAX_REPLY {
        return Failure::Oversized(bytes).report(peer, call.right.writes(), phase);
    }
    if let Outcome::Success { value } = &outcome
        && let Err(error) = validate(call, value)
    {
        return error.report(peer, call.right.writes(), phase);
    }
    outcome
}

#[test]
fn write_receipts_must_match_both_ends_before_success() {
    let id = |tag| format!("dh1.{}.1.{tag}.1", "a".repeat(32)).parse().unwrap();
    let call = Call {
        comb_id: id("c"),
        claim: super::Claim {
            agent: id("a"),
            execution: id("e"),
            turn: id("t"),
            role: Some("worker".into()),
        },
        right: Right::Append,
        operation: Some(id("o")),
        arguments: json!({"slug":"notes/example"}),
    };
    let raw = json!({"slug":"notes/example","hash":"a".repeat(64),"request_id":call.operation,"replayed":true});
    let Outcome::Success { value } = project(1, &call, &raw) else {
        panic!()
    };
    assert!(validate(&call, &value).is_ok());
    assert!(matches!(project(1, &call, &json!({})), Outcome::Uncertain));
    for field in ["hash", "slug", "request_id", "replayed"] {
        let mut bad = raw.clone();
        bad[field] = json!("wrong");
        assert!(matches!(project(1, &call, &bad), Outcome::Uncertain));
    }
    for field in ["comb_id", "slug", "operation_id", "hash", "replayed"] {
        let mut bad = value.clone();
        bad[field] = Value::Null;
        assert!(matches!(
            received(&call, Outcome::Success { value: bad }),
            Outcome::Uncertain
        ));
    }
    let mut get = call;
    get.right = Right::Get;
    get.operation = None;
    let value = json!({"body":"x".repeat(super::MAX_REPLY)});
    assert!(matches!(
        received(&get, Outcome::Success { value }),
        Outcome::ResultTooLarge
    ));
}

#[test]
fn consolidation_requires_both_bound_receipts_at_both_ends() {
    let id = |tag| format!("dh1.{}.1.{tag}.1", "a".repeat(32)).parse().unwrap();
    let call = Call {
        comb_id: id("c"),
        claim: super::Claim {
            agent: id("a"),
            execution: id("e"),
            turn: id("t"),
            role: None,
        },
        right: Right::Consolidate,
        operation: Some(id("o")),
        arguments: json!({"note":"inbox/item","target":"concepts/item"}),
    };
    let key: RequestId = call
        .operation
        .as_ref()
        .unwrap()
        .to_string()
        .parse()
        .unwrap();
    let receipt = |slug: &str, id: &RequestId| json!({"slug":slug,"request_id":id,"hash":"a".repeat(64),"replayed":true});
    let pair = json!({"request_id":key,"target":receipt("concepts/item",&key),"note":receipt("inbox/item",&key.consolidation_source().unwrap())});
    let Outcome::Success { value } = project(1, &call, &pair) else {
        panic!()
    };
    assert!(validate(&call, &value).is_ok());
    for path in [
        "/target",
        "/note",
        "/note/request_id",
        "/target/slug",
        "/note/hash",
        "/target/replayed",
    ] {
        let mut bad = pair.clone();
        *bad.pointer_mut(path).unwrap() = Value::Null;
        assert!(matches!(project(1, &call, &bad), Outcome::Uncertain));
        let mut reply = value.clone();
        reply["receipts"] = bad;
        assert!(matches!(
            received(&call, Outcome::Success { value: reply }),
            Outcome::Uncertain
        ));
    }
}
