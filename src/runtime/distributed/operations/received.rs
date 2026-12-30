//! Check a remote projection against the request before a client can use it
//! to choose a follow-up action. Never trust a sibling node's identifiers.
use super::*;

fn fields(v: &Value, names: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|m| m.len() == names.len() && names.iter().all(|n| m.contains_key(*n)))
}
fn issued(v: &Value, owner: &Id, kind: Kind) -> bool {
    v.as_str().is_some_and(|s| {
        s.parse::<Id>().is_ok_and(|id| {
            id.kind == kind && id.issuer == owner.issuer && id.federation == owner.federation
        })
    })
}
fn agent(a: &Value, target: &Id) -> bool {
    a["id"] == target.to_string()
        && a["remote"] == true
        && a["online"] == true
        && a["node"]
            .as_str()
            .is_some_and(crate::federation::id::valid_alias)
        && a["state"].is_string()
        && a["sandbox"].is_string()
        && ["role", "name"]
            .iter()
            .all(|k| a[*k].is_null() || a[*k].is_string())
}
fn events(page: &Value, target: &Id, after: Option<u64>, before: Option<u64>, limit: u64) -> bool {
    let Some(rows) = page["events"].as_array() else {
        return false;
    };
    let cursor = if before.is_some() { "older" } else { "cursor" };
    if !fields(
        page,
        &["events", cursor, "pruned_through", "history_expired"],
    ) || !page["history_expired"].is_boolean()
        || !page["pruned_through"].is_u64()
        || crate::convert::usize_u64(rows.len()) > limit
    {
        return false;
    }
    let mut prev = after.unwrap_or(0);
    for event in rows {
        let Some(seq) = event["seq"].as_u64() else {
            return false;
        };
        if seq <= prev
            || before.is_some_and(|b| seq >= b)
            || !fields(
                event,
                &[
                    "agent_id",
                    "execution_id",
                    "seq",
                    "type",
                    "timestamp",
                    "data",
                ],
            )
            || !event["execution_id"].is_null()
            || event["agent_id"] != target.to_string()
            || !event["timestamp"].is_number()
            || !event["type"].is_string()
        {
            return false;
        }
        prev = seq;
        let data = &event["data"];
        let a = &data["artifact"];
        if !(fields(data, &[])
            || event["type"] == "assistant_message"
                && (fields(data, &["text"]) && data["text"].is_string()
                    || fields(data, &["artifact"])
                        && fields(a, &["id", "bytes"])
                        && a["bytes"].is_u64()
                        && issued(&a["id"], target, Kind::Artifact))
            || event["type"] == "turn_finished"
                && fields(data, &["status"])
                && matches!(
                    data["status"].as_str(),
                    Some("completed" | "interrupted" | "failed" | "uncertain")
                ))
        {
            return false;
        }
    }
    if let Some(before) = before {
        page["older"].is_null()
            || page["older"]
                .as_u64()
                .is_some_and(|n| n > 0 && n < before && rows.first().is_some_and(|e| e["seq"] == n))
    } else {
        page["cursor"].as_u64().is_some_and(|c| {
            if rows.is_empty() {
                after.is_none_or(|a| a == c) || page["history_expired"] == true
            } else {
                c == prev
            }
        })
    }
}
fn approval_page(value: &Value, target: &Id, limit: i64) -> bool {
    if !fields(value, &["approvals", "next_after"])
        || !value["approvals"].as_array().is_some_and(|a| {
            crate::convert::usize_u64(a.len()) <= limit.cast_unsigned()
                && a.iter().all(Value::is_object)
        })
    {
        return false;
    }
    let Ok(page) = hive_input::decode::object::<_, crate::approvals::ApprovalsPage>(value) else {
        return false;
    };
    page.approvals.iter().all(|a| {
        a.agent_id == target.to_string()
            && a.id.parse::<Id>().is_ok_and(|i| {
                i.federation == target.federation
                    && i.issuer == target.issuer
                    && i.kind == Kind::Approval
            })
    }) && page.next_after.is_none_or(|c| {
        value["next_after"].is_object()
            && page
                .approvals
                .last()
                .is_some_and(|a| a.id == c.id && a.created_at == c.created_at)
    })
}
fn output(value: &Value, id: &Id, offset: u64, limit: u64) -> bool {
    let Ok(o) = hive_input::decode::object::<_, api::OutputResponse>(value) else {
        return false;
    };
    let n = crate::convert::usize_u64(o.text.len());
    o.artifact_id == id.to_string()
        && o.offset == offset
        && n <= limit
        && offset.checked_add(n) == Some(o.next_offset)
        && o.next_offset <= o.bytes
        && o.eof == (o.next_offset == o.bytes)
        && (n > 0 || o.eof)
}
pub(super) fn check(op: &Operation, v: &Value) -> Result<()> {
    let a = &v["agent"];
    let ok = match op {
        Operation::Status { target } => {
            fields(v, &["remote", "agent"])
                && v["remote"] == true
                && fields(
                    a,
                    &[
                        "id", "remote", "node", "online", "stale", "name", "role", "state",
                        "paused", "ended", "sandbox",
                    ],
                )
                && agent(a, target)
                && a["stale"] == false
                && a["ended"].is_boolean()
                && a["paused"].is_boolean()
        }
        Operation::Attach {
            target,
            after,
            before,
            limit,
        } => {
            fields(v, &["live", "agent", "events"])
                && v["live"] == json!({"remote":true,"agent_id":target})
                && fields(
                    a,
                    &[
                        "id",
                        "name",
                        "node",
                        "online",
                        "remote",
                        "role",
                        "sandbox",
                        "state",
                        "task_outcome",
                        "ended_at",
                        "approval_id",
                    ],
                )
                && agent(a, target)
                && (a["approval_id"].is_null() || issued(&a["approval_id"], target, Kind::Approval))
                && events(&v["events"], target, *after, *before, *limit)
        }
        Operation::History {
            target,
            after,
            limit,
        } => events(
            v,
            target,
            Some(after.cast_unsigned()),
            None,
            limit.cast_unsigned(),
        ),
        Operation::Approvals { target, limit, .. } => approval_page(v, target, *limit),
        Operation::Approval { id } => detail_matches(v, id),
        Operation::Output { id, offset, limit } => output(v, id, *offset, *limit),
        _ => false,
    };
    if ok && api::encoded_len(v) <= 1024 * 1024 {
        Ok(())
    } else {
        Err(Error::remote_read_failed(
            "The owner returned an invalid or mismatched remote view.",
        ))
    }
}

fn detail_matches(v: &Value, id: &Id) -> bool {
    let detail = &v["approval"];
    fields(v, &["approval"])
        && fields(
            detail,
            &[
                "id",
                "agent_id",
                "state",
                "title",
                "message",
                "schema",
                "destructive",
                "native",
                "action",
                "created_at",
            ],
        )
        && detail["id"] == id.to_string()
        && issued(&detail["agent_id"], id, Kind::Agent)
        && detail["message"].is_string()
        && matches!(
            detail["state"].as_str(),
            Some("pending" | "answered" | "superseded" | "withdrawn")
        )
        && (detail["action"].is_null()
            || matches!(
                detail["action"].as_str(),
                Some("accept" | "decline" | "cancel")
            ))
        && detail["native"].is_boolean()
        && detail["destructive"].is_boolean()
        && detail["created_at"].is_u64()
        && (detail["title"].is_null() || detail["title"].is_string())
        && (detail["schema"].is_null() || crate::approvals::valid_schema(&detail["schema"]))
}

#[test]
fn reject_foreign_and_substituted_view_references() {
    let id = |slot, kind| Id {
        issuer: slot,
        kind,
        serial: 1,
        federation: "b".repeat(32),
    };
    let a = id(2, Kind::Agent);
    let p = id(2, Kind::Approval);
    let op = Operation::Approval { id: p.clone() };
    let detail = json!({"approval":{"id":p,"agent_id":a,"state":"pending","title":null,"message":"Proceed?",
        "schema":null,"native":false,"destructive":false,"action":null,"created_at":1}});
    check(&op, &detail).unwrap();
    for other in [
        a.clone(),
        id(3, Kind::Approval),
        Id {
            serial: 3,
            ..p.clone()
        },
    ] {
        let mut wrong = detail.clone();
        wrong["approval"]["id"] = json!(other);
        assert!(check(&op, &wrong).is_err());
    }
    let mut wrong = detail;
    wrong["approval"]["agent_id"] = json!(id(3, Kind::Agent));
    assert!(check(&op, &wrong).is_err());
    let file = id(2, Kind::Artifact);
    let output =
        json!({"artifact_id":file,"offset":1,"next_offset":5,"bytes":5,"eof":true,"text":"abcd"});
    let range = |file, start, length| Operation::Output {
        id: file,
        offset: start,
        limit: length,
    };
    check(&range(file.clone(), 1, 4), &output).unwrap();
    assert!(check(&range(file.clone(), 0, 4), &output).is_err());
    assert!(check(&range(file, 1, 3), &output).is_err());
    assert!(check(&range(id(3, Kind::Artifact), 1, 4), &output).is_err());
    let event = json!({"seq":2,"type":"assistant_message","agent_id":a,"timestamp":10,"execution_id":null,
        "data":{"artifact":{"id":id(3,Kind::Artifact),"bytes":99}}});
    let page = json!({"events":[event],"cursor":2,"pruned_through":0,"history_expired":false});
    assert!(
        check(
            &Operation::History {
                target: a,
                after: 0,
                limit: 1
            },
            &page
        )
        .is_err()
    );
}
