//! Check a remote projection against the request before a client can use it
//! to choose a follow-up action. Never trust a sibling node's identifiers.
use super::*;

// Once Apply or Seal has been issued no unbound reply proves refusal.
pub(super) fn answer(op: &Operation, answer: Option<Answer>) -> Result<Reply> {
    if let Operation::Apply { token, .. } | Operation::Seal { token } = op {
        if let Some(Answer::Operation(reply)) = answer
            && matches!(&*reply,Reply::Decided{token: actual,..} if actual==token)
        {
            return Ok(*reply);
        }
        return Err(busy());
    }
    match answer {
        Some(Answer::Operation(reply)) => match (&*reply, op) {
            (Reply::SelectorRefused { selector }, _) => Err(selector.for_operation(op)),
            (Reply::View { value }, _) => {
                check(op, value)?;
                Ok(*reply)
            }
            (
                Reply::ClosedApproval,
                Operation::Prepare {
                    intent:
                        Intent {
                            change: Change::Respond { .. },
                            ..
                        },
                    ..
                },
            ) => Err(Error::approval_closed(
                "This approval is no longer pending.",
            )),
            (
                Reply::LiveRefusal {
                    reason: reason @ (Refusal::Completed | Refusal::Unsupported),
                },
                Operation::Prepare {
                    intent:
                        Intent {
                            change: Change::Live { .. },
                            ..
                        },
                    ..
                },
            ) => {
                // Prepare refused before the origin spent its retry key.
                match reason {
                    Refusal::Completed => {
                        Err(Error::agent_purged("This agent was permanently purged."))
                    }
                    _ => Err(Refusal::Unsupported.error()),
                }
            }
            (Reply::Prepared { .. }, Operation::Prepare { .. }) => Ok(*reply),
            _ => Err(denied()),
        },
        Some(Answer::ReadFailed) if !matches!(op, Operation::Prepare { .. }) => {
            Err(Error::remote_read_failed(
                "The owner could not read the requested data. Check the owner daemon logs.",
            ))
        }
        Some(Answer::Denied) => Err(denied()),
        Some(Answer::InvalidOffset) if matches!(op, Operation::Output { .. }) => Err(
            Error::invalid_artifact_offset("Offset must start at a UTF-8 boundary."),
        ),
        Some(Answer::ArtifactUnavailable) if matches!(op, Operation::Output { .. }) => Err(
            Error::artifact_unavailable("Artifact length or requested offset is invalid."),
        ),
        _ => Err(Error::daemon_unavailable(
            "The remote owner is unavailable.",
        )),
    }
}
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
        && a["state"]
            .as_str()
            .and_then(crate::runtime::domain::AgentState::parse)
            .is_some()
        && a["sandbox"].is_string()
        && serde_json::from_value::<Sandbox>(a["sandbox"].clone()).is_ok()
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
    let Some(pruned) = page["pruned_through"]
        .as_u64()
        .filter(|v| i64::try_from(*v).is_ok())
    else {
        return false;
    };
    let mut prev = after.unwrap_or(0).max(pruned);
    for event in rows {
        let Some(seq) = event["seq"].as_u64() else {
            return false;
        };
        if seq <= prev
            || i64::try_from(seq).is_err()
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
            || !event["timestamp"].is_i64()
            || event["type"]
                .as_str()
                .and_then(crate::runtime::domain::EventKind::parse)
                .is_none()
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
    let expired = page["history_expired"] == true;
    if let Some(before) = before {
        expired == (page["older"].is_null() && pruned > 0)
            && (page["older"].is_null()
                || page["older"].as_u64().is_some_and(|n| {
                    n > pruned && n < before && rows.first().is_some_and(|e| e["seq"] == n)
                }))
    } else {
        page["cursor"] == prev && after.map_or(!expired || pruned > 0, |a| expired == (a < pruned))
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
fn status(v: &Value, target: &Id) -> bool {
    let a = &v["agent"];
    fields(v, &["remote", "agent"])
        && v["remote"] == true
        && fields(
            a,
            &[
                "id",
                "remote",
                "node",
                "online",
                "stale",
                "name",
                "role",
                "state",
                "paused",
                "ended",
                "sandbox",
                "observed_at",
                "cached",
                "task_outcome",
                "active_turn",
                "queued",
                "held_for_build",
                "steering_supported",
            ],
        )
        && agent(a, target)
        && a["stale"] == false
        && a["ended"].is_boolean()
        && a["paused"].is_boolean()
        && a["steering_supported"].is_boolean()
        && a["observed_at"].is_u64()
        && a["cached"] == false
        && a["queued"].is_u64()
        && a["task_outcome"]
            .as_str()
            .and_then(crate::runtime::domain::TaskOutcome::parse)
            .is_some()
        && (a["active_turn"].is_null() || issued(&a["active_turn"], target, Kind::Turn))
        && serde_json::from_value::<Option<api::RequiredBuild>>(a["held_for_build"].clone()).is_ok()
}
pub(super) fn check(op: &Operation, v: &Value) -> Result<()> {
    let a = &v["agent"];
    let ok = match op {
        Operation::Agents {
            network,
            owner,
            after,
            limit,
        } => super::super::listing::valid_page(v, network, *owner, *after, *limit),
        Operation::Status { target } => status(v, target),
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
                && a["task_outcome"]
                    .as_str()
                    .and_then(crate::runtime::domain::TaskOutcome::parse)
                    .is_some()
                && (a["ended_at"].is_null() || a["ended_at"].is_u64())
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

#[test]
fn peer_pages_have_consistent_pruning_and_make_progress() {
    let target = Id {
        issuer: 2,
        kind: Kind::Agent,
        serial: 1,
        federation: "b".repeat(32),
    };
    let file = Id {
        kind: Kind::Artifact,
        ..target.clone()
    };
    for (next, bytes, eof, ok) in [
        (0, 8, false, false),
        (4, 8, true, false),
        (4, 3, false, false),
        (4, 4, true, true),
        (4, 8, false, true),
    ] {
        let page = json!({"artifact_id":file,"offset":0,"text":"🦀","next_offset":next,"bytes":bytes,"eof":eof});
        assert_eq!(check_output(&file, 0, 4, &page).is_ok(), ok);
    }
    let mut page = json!({"events":[],"pruned_through":11,"history_expired":true,"cursor":11});
    assert!(events(&page, &target, Some(10), None, 1));
    assert!(!events(&page, &target, Some(11), None, 1));
    page["cursor"] = json!(u64::MAX);
    assert!(!events(&page, &target, Some(10), None, 1));
    let mut back = json!({"events":[],"pruned_through":11,"history_expired":true,"older":null});
    assert!(events(&back, &target, None, Some(20), 1));
    back["history_expired"] = json!(false);
    assert!(!events(&back, &target, None, Some(20), 1));
    back["older"] = json!(13);
    back["events"] = json!([{"agent_id":target,"execution_id":null,"timestamp":1,"type":"turn_started","seq":13,"data":{}}]);
    assert!(events(&back, &target, None, Some(20), 1));
    for (key, value) in [("timestamp", json!(1.5)), ("type", json!("not_an_event"))] {
        let mut bad = back.clone();
        bad["events"][0][key] = value;
        assert!(!events(&bad, &target, None, Some(20), 1));
    }
    back["pruned_through"] = json!(13);
    assert!(!events(&back, &target, None, Some(20), 1));
}
