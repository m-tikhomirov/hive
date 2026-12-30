//! Public fields only. Authored content is shared with readers of the root.
//! Never include the native Markdown, page seal, run or bridge record.
use super::{Call, Id, Kind, Outcome, Right, Value, json};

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
pub(super) enum Failure {
    Malformed,
    Oversized(usize),
}

pub(super) fn present(call: &Call, raw: &Value) -> Result<Outcome, Failure> {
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
            value["slug"] = raw["slug"].clone();
            value["hash"] = raw["hash"].clone();
            value["replayed"] = raw["replayed"].clone();
        }
    }
    let bytes = crate::runtime::api::encoded_len(&value);
    if bytes > 1024 * 1024 {
        Err(Failure::Oversized(bytes))
    } else {
        Ok(Outcome::Success { value })
    }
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
            role: "worker".into(),
        },
        right: Right::Get,
        operation: None,
        arguments: json!({}),
    };
    let raw = json!({"page":{"compiled":"Summary","timeline":[
        {"metadata":{"consolidation":{}}, "text":"private payload"},
        {"metadata":{"source":"review:explicit-decision"}, "text":"private decision"},
        {"metadata":{}, "text":"Source payload (JSON): private"},
        {"metadata":{"actor":{"role":"private"}}, "text":"Authored"}
    ]},"markdown":"private"});
    let Ok(Outcome::Success { value }) = present(&call, &raw) else {
        panic!()
    };
    assert!(!value.to_string().contains("private"));
    assert_eq!(value["page"]["timeline"][3]["text"], "Authored");
    assert!(matches!(
        present(&call, &json!({})),
        Err(Failure::Malformed)
    ));
    let big = json!({"page":{"compiled":"x".repeat(1024 * 1024),"timeline":[]}});
    assert!(matches!(present(&call, &big), Err(Failure::Oversized(n)) if n > 1024 * 1024));
    call.right = Right::Search;
    let raw = json!({"coverage":{"total":3,"rejected":2,"path":"private"},"fallback":true,
        "results":[{"zone":"timeline","snippet":"private","highlights":["private"],"heading":"private"},
                   {"zone":"compiled","snippet":"Summary"}]});
    let Ok(Outcome::Success { value }) = present(&call, &raw) else {
        panic!()
    };
    assert!(!value.to_string().contains("private"));
    assert_eq!(value["results"][1]["snippet"], "Summary");
    assert_eq!(value["coverage"]["rejected"], 2);
    assert_eq!(value["fallback"], true);
}
