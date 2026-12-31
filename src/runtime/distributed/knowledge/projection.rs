//! Public fields only. Authored content is shared with readers of the root.
//! Never include the native Markdown, page seal, run or bridge record.
use super::{Call, Id, Kind, Outcome, Right, Value, json};
use comb_protocol::values::{ContentHash, RequestId, Slug};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mutation {
    slug: Slug,
    hash: ContentHash,
    request_id: RequestId,
    replayed: bool,
}

fn pick(raw: &Value, keys: &[&str]) -> Value {
    let mut out = json!({});
    for &key in keys {
        if let Some(v) = raw.get(key) {
            out[key] = v.clone();
        }
    }
    out
}
fn actor(call: &Call, v: &Value) -> Option<String> {
    let id = v["id"].as_str()?.parse::<Id>().ok()?;
    (v["kind"] == "agent"
        && id.kind == Kind::Agent
        && id.issuer == call.claim.agent.issuer
        && id.federation == call.claim.agent.federation)
        .then(|| id.to_string())
}
enum Failure {
    Malformed,
    Receipt(serde_json::Error),
    Oversized(usize),
}

fn present(call: &Call, raw: &Value) -> Result<Outcome, Failure> {
    let store = &call.comb_id;
    let mut value = json!({"comb_id":store});
    match call.right {
        Right::Search => {
            let Some(rows) = raw["results"].as_array() else {
                return Err(Failure::Malformed);
            };
            value["results"] = Value::Array(
                rows.iter()
                    .map(|row| {
                        let mut public = pick(
                            row,
                            &[
                                "title",
                                "type",
                                "slug",
                                "score",
                                "matched_by",
                                "zone",
                                "unverified",
                                "page_unverified",
                            ],
                        );
                        // An index hit cannot prove that a timeline chunk
                        // is authored text. Keep excerpts only from summaries.
                        if row["zone"] == "compiled" {
                            for field in ["snippet", "highlights", "heading"] {
                                public[field] = row[field].clone();
                            }
                        }
                        public["comb_id"] = json!(store);
                        public
                    })
                    .collect(),
            );
            value["mode"] = raw["mode"].clone();
            value["fallback"] = raw["fallback"].clone();
            if raw["coverage"].is_object() {
                value["coverage"] = pick(
                    &raw["coverage"],
                    &["total", "embedded", "pending", "rejected"],
                );
            }
        }
        Right::Get => {
            let page = &raw["page"];
            let Some(entries) = page["timeline"].as_array() else {
                return Err(Failure::Malformed);
            };
            let timeline:Vec<_>=entries.iter().map(|entry|{
                let m=&entry["metadata"];
                // Comb-generated records can contain a complete nested
                // document with its original seals, actors and run metadata.
                let authored=m["consolidation"].is_null() && m["source"]!="review:explicit-decision"
                    && entry["text"].as_str().is_some_and(|v|!v.starts_with("Source payload (JSON):"));
                json!({"text":authored.then_some(&entry["text"]),"source":m["source"],"at":m["at"],"agent_id":actor(call,&m["actor"]),
                    "evidence":{"comb_id":store,"slug":raw["slug"],"hash":raw["hash"],"id":m["id"]}})
            }).collect();
            value["slug"] = raw["slug"].clone();
            value["hash"] = raw["hash"].clone();
            value["unverified"] = raw["unverified"].clone();
            value["page"] = json!({"compiled":page["compiled"],"metadata":pick(&page["metadata"],&["title","type","tags","aliases"]),
                "author_id":actor(call,&page["metadata"]["author"]),"timeline":timeline});
        }
        _ => {
            let receipt: Mutation = hive_input::decode::object(raw).map_err(Failure::Receipt)?;
            let operation = call.operation.as_ref().ok_or(Failure::Malformed)?;
            if receipt.request_id.as_str() != operation.to_string() {
                return Err(Failure::Malformed);
            }
            value["slug"] = json!(receipt.slug);
            value["hash"] = json!(receipt.hash);
            value["replayed"] = json!(receipt.replayed);
            value["operation_id"] = json!(operation);
        }
    }
    validate(call, &value)?;
    Ok(Outcome::Success { value })
}

fn valid_slug(v: &Value) -> bool {
    v.as_str().is_some_and(|s| s.parse::<Slug>().is_ok())
}

fn only(v: &Value, fields: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|m| m.keys().all(|key| fields.contains(&key.as_str())))
}
fn optional_actor(call: &Call, v: &Value) -> bool {
    v.is_null()
        || v.as_str().is_some_and(|s| {
            s.parse::<Id>().is_ok_and(|id| {
                id.kind == Kind::Agent
                    && id.issuer == call.claim.agent.issuer
                    && id.federation == call.claim.agent.federation
            })
        })
}
fn valid_page(call: &Call, v: &Value) -> bool {
    let p = &v["page"];
    let m = &p["metadata"];
    only(v, &["comb_id", "slug", "hash", "unverified", "page"])
        && v["unverified"].is_boolean()
        && only(p, &["author_id", "metadata", "timeline", "compiled"])
        && p["compiled"].is_string()
        && p.get("author_id")
            .is_some_and(|id| optional_actor(call, id))
        && only(m, &["title", "type", "tags", "aliases"])
        && ["title", "type"].iter().all(|field| m[*field].is_string())
        && ["tags", "aliases"].iter().all(|field| {
            m.get(*field).is_none_or(|a| {
                a.as_array()
                    .is_some_and(|tags| tags.iter().all(Value::is_string))
            })
        })
        && p["timeline"].as_array().is_some_and(|entries| {
            entries.iter().all(|item| {
                let e = &item["evidence"];
                only(item, &["text", "source", "at", "agent_id", "evidence"])
                    && item
                        .get("text")
                        .is_some_and(|t| t.is_null() || t.is_string())
                    && item
                        .get("agent_id")
                        .is_some_and(|i| optional_actor(call, i))
                    && item["source"].is_string()
                    && item["at"]
                        .as_str()
                        .is_some_and(|at| at.parse::<comb_protocol::values::Timestamp>().is_ok())
                    && only(e, &["comb_id", "slug", "hash", "id"])
                    && e["comb_id"] == v["comb_id"]
                    && e["slug"] == v["slug"]
                    && e["hash"] == v["hash"]
                    && e["id"]
                        .as_str()
                        .is_some_and(|id| id.parse::<comb_protocol::values::EvidenceId>().is_ok())
            })
        })
}
fn valid_search(v: &Value) -> bool {
    only(v, &["comb_id", "mode", "results", "coverage", "fallback"])
        && matches!(v["mode"].as_str(), Some("text" | "vector" | "hybrid"))
        && v.get("fallback")
            .is_some_and(|f| f.is_null() || f.is_string())
        && v.get("coverage").is_none_or(|c| {
            only(c, &["total", "embedded", "pending", "rejected"])
                && c.as_object()
                    .is_some_and(|fields| fields.values().all(Value::is_u64))
        })
        && v["results"]
            .as_array()
            .is_some_and(|hits| hits.iter().all(|row| valid_hit(&v["comb_id"], row)))
}
fn valid_hit(store: &Value, row: &Value) -> bool {
    only(
        row,
        &[
            "comb_id",
            "title",
            "type",
            "slug",
            "score",
            "matched_by",
            "zone",
            "unverified",
            "page_unverified",
            "snippet",
            "highlights",
            "heading",
        ],
    ) && row["comb_id"] == *store
        && valid_slug(&row["slug"])
        && row["title"].is_string()
        && row["type"].is_string()
        && row["score"].is_number()
        && row["matched_by"].is_string()
        && row["unverified"].is_boolean()
        && row["page_unverified"].is_boolean()
        && match row["zone"].as_str() {
            Some("compiled") => {
                row["snippet"].is_string()
                    && row["highlights"].as_array().is_some_and(|ranges| {
                        ranges.iter().all(|r| {
                            r.as_array()
                                .is_some_and(|a| a.len() == 2 && a.iter().all(Value::is_u64))
                        })
                    })
                    && row["heading"].is_string()
            }
            Some("timeline") => ["snippet", "highlights", "heading"]
                .iter()
                .all(|k| row.get(k).is_none()),
            _ => false,
        }
}

// Both the owner (before settling the key) and origin (before returning
// success) require the same public result for this exact operation.
fn validate(call: &Call, value: &Value) -> Result<(), Failure> {
    let bytes = crate::runtime::api::encoded_len(value);
    if bytes > 1024 * 1024 {
        return Err(Failure::Oversized(bytes));
    }
    if value["comb_id"] != json!(call.comb_id) {
        return Err(Failure::Malformed);
    }
    let valid = if call.right == Right::Search {
        valid_search(value)
    } else {
        let slug = &value["slug"];
        if !valid_slug(slug)
            || (call.right != Right::Capture && *slug != call.arguments["slug"])
            || value["hash"]
                .as_str()
                .is_none_or(|s| s.parse::<ContentHash>().is_err())
        {
            return Err(Failure::Malformed);
        }
        if call.right == Right::Get {
            valid_page(call, value)
        } else {
            value.as_object().is_some_and(|fields| fields.len() == 5)
                && value["replayed"].is_boolean()
                && call.operation.is_some()
                && value["operation_id"] == json!(call.operation)
        }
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
    if let Outcome::Success { value } = &outcome
        && let Err(error) = validate(call, value)
    {
        return error.report(call.comb_id.issuer, call.right.writes(), "peer_reply");
    }
    outcome
}

#[test]
fn remote_projection_excludes_generated_timeline_content_and_index_excerpts() {
    let id = |tag| format!("dh1.{}.1.{tag}.1", "a".repeat(32)).parse().unwrap();
    let mut call = Call {
        comb_id: id("c"),
        claim: super::Claim {
            agent: id("a"),
            execution: id("e"),
            turn: id("t"),
            role: Some("worker".into()),
        },
        right: Right::Get,
        operation: None,
        arguments: json!({"slug":"notes/example"}),
    };
    let mut raw = json!({"slug":"notes/example","hash":"a".repeat(64),"unverified":false,"page":{"compiled":"Summary","timeline":[
        {"metadata":{"consolidation":{}}, "text":"private payload"},
        {"metadata":{"source":"review:explicit-decision"}, "text":"private decision"},
        {"metadata":{}, "text":"Source payload (JSON): private"},
        {"metadata":{"actor":{"role":"private"}}, "text":"Authored"}
    ]},"markdown":"private"});
    raw["page"]["metadata"] = json!({"title":"Example","type":"note"});
    for entry in raw["page"]["timeline"].as_array_mut().unwrap() {
        entry["metadata"]["id"] = json!(comb_protocol::values::EvidenceId::generate());
        entry["metadata"]["at"] = json!(comb_protocol::values::Timestamp::now());
        if entry["metadata"]["source"].is_null() {
            entry["metadata"]["source"] = json!("test");
        }
    }
    let Ok(Outcome::Success { value }) = present(&call, &raw) else {
        panic!()
    };
    assert!(!value.to_string().contains("private"));
    assert_eq!(value["page"]["timeline"][3]["text"], "Authored");
    for pointer in ["/page/metadata", "/page/timeline/0/evidence", "/page"] {
        let mut forged = value.clone();
        forged.pointer_mut(pointer).unwrap()["bridge"] = json!("private");
        assert!(matches!(
            received(&call, Outcome::Success { value: forged }),
            Outcome::Unavailable
        ));
    }
    let mut forged = value.clone();
    forged["page"]["timeline"][0]["agent_id"] = json!(format!("dh1.{}.2.a.1", "a".repeat(32)));
    assert!(matches!(
        received(&call, Outcome::Success { value: forged }),
        Outcome::Unavailable
    ));
    assert!(matches!(
        present(&call, &json!({})),
        Err(Failure::Malformed)
    ));
    let big = json!({"page":{"compiled":"x".repeat(1024 * 1024),"timeline":[]}});
    assert!(matches!(present(&call, &big), Err(Failure::Oversized(n)) if n > 1024 * 1024));
    call.right = Right::Search;
    let hit = |zone: &str, text: &str| {
        json!({"slug":"notes/example","title":"Example","type":"note",
        "zone":zone,"snippet":text,"highlights":[],"heading":"heading","score":1.0,
        "matched_by":"text","unverified":false,"page_unverified":false})
    };
    let raw = json!({"mode":"text","coverage":{"total":3,"rejected":2,"path":"private"},"fallback":null,
        "results":[hit("timeline","private"),hit("compiled","Summary")]});
    let Ok(Outcome::Success { value }) = present(&call, &raw) else {
        panic!()
    };
    assert!(!value.to_string().contains("private"));
    assert_eq!(value["results"][1]["snippet"], "Summary");
    assert_eq!(value["coverage"]["rejected"], 2);
    assert!(value["fallback"].is_null());
    for pointer in ["", "/results/0", "/coverage"] {
        let mut forged = value.clone();
        forged.pointer_mut(pointer).unwrap()["markdown"] = json!("private");
        assert!(matches!(
            received(&call, Outcome::Success { value: forged }),
            Outcome::Unavailable
        ));
    }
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
    let value = json!({"body":"x".repeat(1024*1024)});
    assert!(matches!(
        received(&get, Outcome::Success { value }),
        Outcome::ResultTooLarge
    ));
}
