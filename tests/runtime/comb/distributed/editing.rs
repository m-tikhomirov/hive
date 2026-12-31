//! Delegation, native receipts and author mapping across three independent owners.
use super::*;
use crate::distributed::{enroll, projects};

fn set_roles(service: &mut CombService, record: &std::path::Path, roles: &[&str]) {
    service.stop();
    let conn = Connection::read(&service.directory.path().join("remote.json")).unwrap();
    let prior = fs::read(record).unwrap();
    let listing = ::comb::service::auth::set_reviewers(
        service.directory.path(),
        &conn,
        roles.iter().map(|s| (*s).into()).collect(),
    )
    .unwrap();
    assert_eq!(listing.id, conn.credential.id);
    assert_eq!(fs::read(record).unwrap(), prior);
    service.registered(record);
}

fn lost_receipt(owner: &Harness, response: &Value) {
    let db = rusqlite::Connection::open(owner.root.join("runtime/runtime.sqlite")).unwrap();
    assert_eq!(db.execute("UPDATE dh_knowledge_writes SET decision=NULL,request='lost-result' WHERE operation=?1 AND decision IS NOT NULL",[response["operation_id"].as_str().unwrap()]).unwrap(),1);
}

fn edit(
    worker: &Harness,
    agent: &str,
    id: &Value,
    slug: &str,
    change: (&str, &str, &str),
) -> Value {
    let (old, new, key) = change;
    let before = remote_tool(worker, agent, "comb_get", json!({"comb_id":id,"slug":slug}));
    let page = &before["result"];
    let markdown = page["markdown"].as_str().unwrap();
    assert!(markdown.contains(old));
    json!({"comb_id":id,"slug":slug,"expected_hash":page["hash"],"markdown":markdown.replacen(old,new,1),"run":"remote-edit","request_id":key})
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "Keep the authority changes and the same in-flight receipts visible together"
)]
fn remote_worker_edits_and_review_survive_role_changes() {
    let (mut owner, mut worker, mut lead, operator) = (
        Harness::new(),
        Harness::new(),
        Harness::new(),
        Harness::new(),
    );
    enroll(&[
        (&owner, "alpha"),
        (&worker, "beta"),
        (&lead, "gamma"),
        (&operator, "master"),
    ]);
    let mut service = CombService::new();
    let id = export_store(&owner, &mut service);
    let record = PathBuf::from(
        rusqlite::Connection::open(owner.root.join("runtime/runtime.sqlite"))
            .unwrap()
            .query_row(
                "SELECT registration FROM dh_knowledge_roots WHERE retired=0",
                [],
                |r| r.get::<_, String>(0),
            )
            .unwrap(),
    );
    projects(&worker);
    owner.start();
    worker.start();
    lead.start();
    let reviewer = lead.spawn("reply:ready");
    lead.settled(&reviewer);
    for f in [&worker, &lead] {
        support::wait::wait_until(
            support::wait::TEST_TIMEOUT,
            support::wait::POLL_INTERVAL,
            "connected reviewer",
            || {
                let peers = ctl(f, &["nodes"]);
                (peers["nodes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|n| n["online"] == true)
                    .count()
                    == 2)
                    .then_some(())
            },
        );
    }
    let child = remote_tool(
        &lead,
        &reviewer,
        "hive_spawn",
        json!({"node":"beta","project":"api","role":"reviewer","body":"reply:ready","request_id":"delegate"}),
    );
    let writer = child["agent_id"].as_str().unwrap();
    worker.settled(writer);
    let slug = TARGET;
    consolidate(&worker, writer, &owner, &service, &id);
    let update = edit(
        &worker,
        writer,
        &id,
        slug,
        ("Measured contention", "Confirmed contention", "edit"),
    );
    let win = remote_tool(&worker, writer, "comb_put", update.clone());
    let stale = hosted(&lead, &reviewer, "comb_put", update.clone(), false);
    assert_eq!(stale["error"]["code"], "conflict", "{stale}");
    let view = remote_tool(
        &lead,
        &reviewer,
        "comb_get",
        json!({"slug":slug,"comb_id":id}),
    );
    assert_eq!(view["result"], service.get(slug));
    assert_eq!(view["authors"][writer], writer);
    let promote = json!({"comb_id":id,"slug":slug,"expected_hash":win["hash"],"run":"verify","request_id":"promote"});
    let denial = hosted(&lead, &reviewer, "comb_promote", promote.clone(), false);
    assert_eq!(denial["error"]["code"], "forbidden", "{denial}");
    set_roles(&mut service, &record, &["implementor"]);
    let approval = remote_tool(&lead, &reviewer, "comb_promote", promote.clone());
    assert_eq!(service.get(slug)["unverified"], false);
    lost_receipt(&owner, &win);
    let replay = remote_tool(&worker, writer, "comb_put", update);
    assert_eq!(replay["operation_id"], win["operation_id"]);
    assert_eq!(replay["replayed"], true);
    let (decision, confirmed) = review_proposal(&worker, writer, &lead, &reviewer, &id);
    set_roles(&mut service, &record, &[]);
    for (name, input, proof) in [
        ("comb_promote", promote, approval),
        ("comb_decide", decision, confirmed),
    ] {
        lost_receipt(&owner, &proof);
        let replay = remote_tool(&lead, &reviewer, name, input);
        assert_eq!(replay["replayed"], true);
        assert_eq!(replay["operation_id"], proof["operation_id"]);
    }
    let fresh = hosted(
        &lead,
        &reviewer,
        "comb_promote",
        json!({"slug":slug,"comb_id":id,"expected_hash":service.get(slug)["hash"],"request_id":"forbidden"}),
        false,
    );
    assert_eq!(fresh["error"]["code"], "forbidden");
    let large = json!({"name":"comb_put","expand_page":true,"arguments":{"comb_id":id,"slug":"concepts/large","markdown":"---\ntitle: Big\n---\nBody ","request_id":"big"}});
    worker.ok(json!({"op":"send","target":writer,"body":format!("tool:{large}")}));
    worker.settled(writer);
    assert!(
        service.get("concepts/large")["markdown"]
            .as_str()
            .unwrap()
            .len()
            > 65536
    );
}

const TARGET: &str = "concepts/writer";
fn consolidate(worker: &Harness, writer: &str, owner: &Harness, service: &CombService, id: &Value) {
    let slug = TARGET;
    let create = json!({"comb_id":id,"slug":slug,"markdown":"---\ntitle: Writer\n---\nInitial summary","run":"origin","request_id":"create"});
    let initial = remote_tool(worker, writer, "comb_put", create.clone());
    let capture = json!({"comb_id":id,"text":"Contention observed.","request_id":"evidence","run":"experiment"});
    let note = remote_tool(worker, writer, "comb_capture", capture.clone());
    let fold = json!({"comb_id":id,"note":note["slug"],"target":slug,"note_hash":note["hash"],"target_hash":initial["hash"],"summary":"Measured contention. [evidence:new]","run":"consolidate","request_id":"fold"});
    let mut bad = fold.clone();
    bad["summary"] = json!("  ");
    bad["request_id"] = json!("badfold");
    let refused = hosted(worker, writer, "comb_consolidate", bad.clone(), false);
    let e = &refused["error"];
    assert_eq!(e["field"], "/arguments/summary", "{e}");
    assert_eq!(e["request_id"], "badfold");
    assert!(e["message"].as_str().unwrap().contains("fresh request_id"));
    assert!(e["operation_id"].is_string());
    assert_eq!(e["file_committed"], false);
    assert!(e["examples"][0].as_str().unwrap().contains("comb_id"));
    assert_eq!(
        hosted(worker, writer, "comb_consolidate", bad, false),
        refused
    );
    let result = remote_tool(worker, writer, "comb_consolidate", fold.clone());
    let page = service.get(slug);
    let entry = &page["page"]["timeline"][0];
    assert_eq!(entry["metadata"]["run"], "consolidate");
    assert_eq!(entry["metadata"]["actor"]["role"], "reviewer");
    for (name, args, proof) in [
        ("comb_put", create, initial),
        ("comb_capture", capture, note),
        ("comb_consolidate", fold, result),
    ] {
        lost_receipt(owner, &proof);
        let retry = remote_tool(worker, writer, name, args);
        assert_eq!(retry["operation_id"], proof["operation_id"]);
        if name == "comb_consolidate" {
            for field in ["target", "note"] {
                assert_eq!(retry["receipts"][field]["replayed"], true);
                assert_eq!(
                    retry["receipts"][field]["request_id"],
                    proof["receipts"][field]["request_id"]
                );
            }
        } else {
            assert_eq!(retry["replayed"], true);
        }
    }
    assert_eq!(service.get(slug), page);
}

fn review_proposal(
    worker: &Harness,
    writer: &str,
    lead: &Harness,
    reviewer: &str,
    id: &Value,
) -> (Value, Value) {
    let slug = "review/writer";
    let draft = remote_tool(
        worker,
        writer,
        "comb_put",
        json!({"slug":slug,"comb_id":id,"markdown":"---\ntitle: Draft\n---\nProposed merger","request_id":"review"}),
    );
    let input = json!({"slug":slug,"comb_id":id,"expected_hash":draft["hash"],"decision":"reject","reason":"Separate responsibilities.","run":"review","request_id":"decide"});
    let confirmed = remote_tool(lead, reviewer, "comb_decide", input.clone());
    let update = edit(
        worker,
        writer,
        id,
        slug,
        ("Proposed merger", "Updated summary", "revise"),
    );
    remote_tool(worker, writer, "comb_put", update);
    (input, confirmed)
}

#[test]
fn lost_consolidation_evidence_requires_explicit_recopy() {
    let (mut agent, mut owner) = pair();
    let mut service = CombService::new();
    let id = export_store(&owner, &mut service);
    let target = page(&service);
    let note = service.request(Operation::Capture {
        text: "Original evidence".into(),
        request_id: "evidence".parse().unwrap(),
        run: None,
    });
    agent.start();
    owner.start();
    online(&agent);
    let writer = agent.spawn("reply:ready");
    agent.settled(&writer);
    let listing = remote_tool(&agent, &writer, "hive_combs", json!({}));
    let store = &listing["combs"][0];
    for right in ["promote", "decide"] {
        assert!(!store["allow"].as_array().unwrap().contains(&json!(right)));
        assert!(
            store["requires_reviewer"]
                .as_array()
                .unwrap()
                .contains(&json!(right))
        );
    }
    let mut input = json!({"comb_id":id,"note":note["slug"],"target":target["slug"],"note_hash":note["hash"],"target_hash":target["hash"],"summary":"Observed a write. [evidence:new]","run":"experiment","request_id":"first"});
    remote_tool(&agent, &writer, "comb_consolidate", input.clone());
    for field in ["note", "target"] {
        let slug = input[field].as_str().unwrap();
        let raw = service.get(slug);
        let mut document: ::comb::Page = serde_json::from_value(raw["page"].clone()).unwrap();
        document.compiled = format!("External change to {field}");
        fs::write(
            service.directory.path().join(format!("{slug}.md")),
            document.render().unwrap(),
        )
        .unwrap();
    }
    service.request(Operation::Sync);
    for field in ["note", "target"] {
        let doc = service.get(input[field].as_str().unwrap());
        input[format!("{field}_hash")] = doc["hash"].clone();
    }
    input["request_id"] = json!("lost");
    let refused = hosted(&agent, &writer, "comb_consolidate", input.clone(), false);
    let error = &refused["error"];
    assert_eq!(error["code"], "consolidation_conflict", "{refused}");
    assert!(error["message"].as_str().unwrap().contains("recopy"));
    assert_eq!(error["file_committed"], false);
    assert_eq!(
        hosted(&agent, &writer, "comb_consolidate", input.clone(), false),
        refused
    );
    input["request_id"] = json!("repeat");
    input["recopy"] = json!(true);
    let retried = remote_tool(&agent, &writer, "comb_consolidate", input);
    assert_eq!(retried["receipts"]["target"]["replayed"], false);
}
