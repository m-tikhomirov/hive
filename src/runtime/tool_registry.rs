//! Compiled provider-facing tools and stable native request identities.
use super::api;
#[cfg(feature = "comb")]
use comb_protocol::service::mcp;
use serde_json::Value;
#[cfg(feature = "comb")]
use serde_json::json;
use sha2::{Digest, Sha256};
/// Both the worker and provider callback queue retire these on interrupt.
pub(super) fn deferred(name: &str, args: &Value) -> bool {
    (name == "hive_batch"
        && args["operations"].as_array().is_some_and(|ops| {
            ops.iter().any(|op| {
                op.get("node").is_some()
                    || op["target"].as_str().is_some_and(|s| s.starts_with("dh1."))
            })
        }))
        || (matches!(name, "hive_spawn" | "hive_agents") && args.get("node").is_some())
        || ((matches!(name, "hive_read" | "hive_status" | "hive_terminate")
            || name == "hive_send" && matches!(args["mode"].as_str(), Some("steer" | "redirect")))
            && args["target"]
                .as_str()
                .is_some_and(|s| s.starts_with("dh1.") || s.starts_with("artifact:dh1.")))
        || (cfg!(feature = "comb") && (name.starts_with("comb_") || name == "hive_combs"))
}
#[cfg(test)]
pub(super) fn tools(catalog: crate::compatibility::AgentCatalog, reviewer: Option<bool>) -> Value {
    tools_for(catalog, reviewer, false)
}
#[cfg(feature = "comb")]
fn remote_tool(name: &str, remote: bool) -> bool {
    remote
        && (name == "hive_combs" || crate::federation::knowledge::Right::from_tool(name).is_some())
}
#[cfg(feature = "comb")]
pub(super) fn mesh_sample(sample: &mut Value, writes: bool) {
    sample["comb_id"] = json!("dh1.0123456789abcdef0123456789abcdef.2.c.1");
    if writes && !sample["request_id"].is_string() {
        sample["request_id"] = json!("write-1");
    }
}
pub(super) fn tools_for(
    catalog: crate::compatibility::AgentCatalog,
    reviewer: Option<bool>,
    remote: bool,
) -> Value {
    let base = api::catalog_tools(catalog);
    #[cfg(not(feature = "comb"))]
    {
        let _ = (reviewer, remote);
        base.clone()
    }
    #[cfg(feature = "comb")]
    {
        let mut all = base.as_array().cloned().unwrap_or_default();
        if remote {
            all.push(json!({"type":"function","name":"hive_combs","description":"List known Comb exports and operations. The owner checks requires_reviewer operations against your role on use.","inputSchema":{"type":"object","properties":{},"additionalProperties":false}}));
        }
        if reviewer.is_some() || remote {
            for tool in mcp::tools(remote || reviewer.unwrap_or(false)) {
                let shared = remote_tool(&tool.name, remote);
                if !shared && reviewer.is_none() {
                    continue;
                }
                let mut definition = json!({"type":"function","name":tool.name,"description":tool.description,"inputSchema":tool.input_schema});
                if shared {
                    let schema = &mut definition["inputSchema"];
                    schema["properties"]["comb_id"] = json!({"type":"string","description":"Exact ID returned by hive_combs. For comb_search alone, * searches across roots without graph traversal. Allow 1 MiB including the envelope. Omission selects only a configured local Comb."});
                    let local = reviewer.is_some_and(|may_review| {
                        may_review || !matches!(tool.name.as_str(), "comb_decide" | "comb_promote")
                    });
                    let mut description = tool.description;
                    if !local {
                        let writes = crate::federation::knowledge::Right::from_tool(&tool.name)
                            .is_some_and(crate::federation::knowledge::Right::writes);
                        if let Some(samples) = schema["examples"].as_array_mut() {
                            for sample in samples.iter_mut() {
                                mesh_sample(sample, writes);
                            }
                            if let Some(sample) = samples.first() {
                                let base = description
                                    .split_once(" Example: ")
                                    .map_or(description.as_str(), |(base, _)| base);
                                description = format!("{base} Example: {} {sample}", tool.name);
                            }
                        }
                        if !schema["required"].is_array() {
                            schema["required"] = json!([]);
                        }
                        if let Some(required) = schema["required"].as_array_mut() {
                            required.push(json!("comb_id"));
                            if writes && !required.contains(&json!("request_id")) {
                                required.push(json!("request_id"));
                            }
                        }
                    }
                    definition["description"] = json!(format!(
                        "{} Remote writes require an explicit stable request_id. Reuse the exact input after uncertainty. After a stale hash, reread and use a fresh key. With a comb_id, reads wrap the native reply in result alongside comb_id, node_slot and authors. Choose one ID for graphs. For edits, retain the full timeline and pass expected_hash. The owner checks reviewer roles.",
                        description
                    ));
                }
                all.push(definition);
            }
        }
        Value::Array(all)
    }
}
pub(super) fn advertised_for(
    catalog: crate::compatibility::AgentCatalog,
    name: &str,
    reviewer: Option<bool>,
    remote: bool,
) -> bool {
    #[cfg(feature = "comb")]
    if remote_tool(name, remote) {
        return true;
    }
    #[cfg(not(feature = "comb"))]
    let _ = remote;
    advertised(catalog, name, reviewer)
}
pub(super) fn advertised(
    catalog: crate::compatibility::AgentCatalog,
    name: &str,
    reviewer: Option<bool>,
) -> bool {
    #[cfg(feature = "comb")]
    if name.starts_with("comb_") {
        return reviewer
            .is_some_and(|reviewer| mcp::tools(reviewer).iter().any(|t| t.name == name));
    }
    #[cfg(not(feature = "comb"))]
    let _ = reviewer;
    api::catalog_tools(catalog)
        .as_array()
        .is_some_and(|tools| tools.iter().any(|t| t["name"] == name))
}

pub(super) fn request_id(execution: &str, turn: &str, native: &impl serde::Serialize) -> String {
    let bytes = crate::api::json_text((execution, turn, native));
    format!("{:x}", Sha256::digest(bytes.as_bytes()))
}

#[cfg(test)]
mod identity_tests;

#[cfg(all(test, not(feature = "comb")))]
#[test]
fn core_native_catalog_omits_comb_even_with_a_saved_binding() {
    let expected: Value = serde_json::from_str(include_str!("api/tool_schemas_core.json")).unwrap();
    for binding in [None, Some(false), Some(true)] {
        assert_eq!(
            tools(crate::compatibility::AgentCatalog::V1, binding),
            expected
        );
        assert!(!advertised(
            crate::compatibility::AgentCatalog::V1,
            "comb_get",
            binding
        ));
        for name in ["comb_graph_query", "comb_search"] {
            assert!(!advertised(
                crate::compatibility::AgentCatalog::V1,
                name,
                binding
            ));
        }
        assert!(!advertised(
            crate::compatibility::AgentCatalog::V1,
            "hive_evidence",
            binding
        ));
        assert!(advertised(
            crate::compatibility::AgentCatalog::V1,
            "hive_send",
            binding
        ));
    }
}

#[cfg(test)]
#[test]
fn saved_catalog_is_required_and_unsupported_catalogs_are_not_rebound() {
    let agent = crate::runtime::test_support::AgentBuilder::new("catalog").build();
    let original = serde_json::to_value(&agent).unwrap();
    assert_eq!(original["tool_catalog"], 3);
    let mut legacy = original.clone();
    legacy["tool_catalog"] = serde_json::json!(1);
    let legacy: crate::runtime::domain::Agent = serde_json::from_value(legacy).unwrap();
    crate::compatibility::contract(
        "agent-catalog.json",
        &serde_json::json!({"tool_catalog": legacy.tool_catalog}),
    );
    crate::compatibility::contract(
        "v2/agent-catalog.json",
        &serde_json::json!({"tool_catalog": crate::compatibility::AgentCatalog::V2}),
    );
    crate::compatibility::contract(
        "v3/agent-catalog.json",
        &serde_json::json!({"tool_catalog": agent.tool_catalog}),
    );
    for replacement in [
        None,
        Some(serde_json::json!(4)),
        Some(serde_json::json!(null)),
    ] {
        let mut raw = original.clone();
        if let Some(value) = replacement {
            raw["tool_catalog"] = value;
        } else {
            raw.as_object_mut().unwrap().remove("tool_catalog");
        }
        assert!(serde_json::from_value::<crate::runtime::domain::Agent>(raw).is_err());
    }
    let restored: crate::runtime::domain::Agent = serde_json::from_value(original).unwrap();
    assert_eq!(
        tools(restored.tool_catalog, None),
        tools(agent.tool_catalog, None)
    );
}

#[cfg(all(test, feature = "comb"))]
#[test]
fn remote_only_tools_are_pinned_and_require_a_selector() {
    let tools = tools_for(crate::compatibility::AgentCatalog::CURRENT, None, true);
    let tools = tools.as_array().unwrap();
    for name in [
        "hive_combs",
        "comb_get",
        "comb_append",
        "comb_search",
        "comb_graph",
        "comb_graph_query",
        "comb_list",
        "comb_links",
        "comb_backlinks",
        "comb_put",
        "comb_consolidate",
        "comb_promote",
        "comb_decide",
    ] {
        let t = tools.iter().find(|t| t["name"] == name).unwrap();
        if name.starts_with("comb_") {
            assert!(t["inputSchema"]["properties"]["comb_id"].is_object());
            assert!(
                t["inputSchema"]["required"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("comb_id"))
            );
        }
    }
    assert!(tools.iter().find(|t| t["name"] == "comb_search").unwrap()["inputSchema"]["properties"]["graph"].is_object());
}

#[cfg(all(test, feature = "comb"))]
#[test]
fn mesh_examples_include_selectors_and_parse_on_the_native_tool() {
    for local in [None, Some(false)] {
        let tools = tools_for(crate::compatibility::AgentCatalog::CURRENT, local, true);
        for t in tools.as_array().unwrap() {
            let schema = &t["inputSchema"];
            if !schema["required"]
                .as_array()
                .is_some_and(|r| r.contains(&json!("comb_id")))
            {
                continue;
            }
            let name = t["name"].as_str().unwrap();
            let mut sample = schema["examples"][0].clone();
            assert!(
                t["description"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("Example: {name} {sample}")),
                "{name}"
            );
            for key in schema["required"].as_array().unwrap() {
                assert!(sample.get(key.as_str().unwrap()).is_some(), "{name}: {key}");
            }
            let id = sample.as_object_mut().unwrap().remove("comb_id").unwrap();
            assert!(
                id.as_str()
                    .unwrap()
                    .parse::<crate::federation::id::Id>()
                    .is_ok()
            );
            mcp::operation(name, sample, None).unwrap();
        }
    }
}
