//! The origin and worker use separate daemons, databases and mock agent homes.
use super::*;

fn wait_join(f: &Harness, value: &Value) -> Value {
    let join = value["join"]["join_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{value}"));
    ctl(f, &["wait", "--join", join, "--timeout", "12"])
}

fn db(f: &Harness) -> rusqlite::Connection {
    rusqlite::Connection::open(f.root.join("runtime/runtime.sqlite")).unwrap()
}
fn count(f: &Harness, sql: &str) -> i64 {
    db(f).query_row(sql, [], |row| row.get(0)).unwrap()
}
fn until(f: &Harness, sql: &str, expected: i64) {
    support::wait::wait_until(
        support::wait::TEST_TIMEOUT,
        support::wait::POLL_INTERVAL,
        "durable result transition",
        || (count(f, sql) == expected).then_some(()),
    );
}

#[test]
fn atomic_batch_replays_offline_letters_and_local_work() {
    let (mut a, mut b) = pair();
    let local = peer_agent(&mut a);
    let remote = peer_agent(&mut b);
    a.start();
    b.start();
    see(&a, "beta", &remote);
    b.shutdown();
    let mut batch = json!({"op":"batch","join":{},"operations":[
        {"op":"send","target":remote,"body":"reply:delayed","delay_seconds":1,"request_id":"remote"},
        {"op":"send","target":local,"body":"reply:local","request_id":"local"}]});
    let mut bad = batch.clone();
    bad["operations"][1]["body"] = Value::Null;
    assert!(a.call_id("atomic", bad)["error"].is_object());
    assert_eq!(count(&a, "select count(*) from dh_outbox"), 0);
    let accepted = a.call_id("atomic", batch.clone());
    assert_eq!(
        accepted["results"][0]["delivery_state"], "queued_remote",
        "{accepted}"
    );
    assert_eq!(a.call_id("atomic", batch.clone()), accepted);
    batch["operations"][1]["body"] = json!("changed");
    assert!(a.call_id("atomic", batch)["error"].is_object());
    a.shutdown();
    b.start();
    a.start();
    let result = wait_join(&a, &accepted);
    for (i, answer) in ["reply:delayed", "reply:local"].iter().enumerate() {
        assert_eq!(result["members"][i]["output"]["text"], *answer, "{result}");
        assert_eq!(
            result["members"][i]["message_id"],
            accepted["join"]["members"][i]
        );
    }
    until(
        &b,
        "select count(*) from dh_sources where closed=1 and retained is null",
        1,
    );
    assert_eq!(count(&a, "select count(*) from dh_outbox"), 1);
}

#[test]
fn live_batch_is_explicit_and_keeps_ordered_partial_failure() {
    let (mut a, mut b) = pair();
    let target = peer_agent(&mut b);
    projects(&b);
    a.start();
    b.start();
    see(&a, "beta", &target);
    let mut args = json!({"op":"batch","join":{},"operations":[
        {"op":"spawn","node":"beta","project":"api","role":"reviewer","body":"reply:task","one_shot":true,"request_id":"one"},
        {"op":"spawn","node":"beta","project":"api","role":"reviewer","body":"reply:turn","request_id":"two"},
        {"op":"spawn","node":"beta","project":"missing","role":"reviewer","body":"bad","request_id":"three"},
        {"op":"send","target":target,"body":"reply:letter","request_id":"four"}]});
    assert!(a.call_id("live", args.clone())["error"].is_object());
    assert_eq!(count(&b, "select count(*) from dh_inbound"), 0);
    args["per_operation"] = json!(true);
    let file = a.tmp.path().join("live.json");
    fs::write(&file, args["operations"].to_string()).unwrap();
    let accepted = ctl(
        &a,
        &[
            "batch",
            "--per-operation",
            "--join",
            "--operations-file",
            file.to_str().unwrap(),
            "--request-id",
            "live",
        ],
    );
    assert!(
        accepted["results"][2]["error"]["code"].is_string(),
        "{accepted}"
    );
    assert_eq!(
        accepted["results"][2]["error"]["field"], "/project",
        "{accepted}"
    );
    for i in 0..2 {
        assert!(accepted["results"][i]["agent_id"].is_string(), "{accepted}");
        assert_eq!(
            accepted["results"][i]["message_id"],
            accepted["join"]["members"][i]
        );
    }
    assert_eq!(a.call_id("live", args.clone()), accepted);
    let result = wait_join(&a, &accepted);
    for (i, answer) in [(0, "reply:task"), (1, "reply:turn"), (3, "reply:letter")] {
        assert_eq!(result["members"][i]["output"]["text"], answer, "{result}");
    }
    assert_eq!(result["members"][2]["outcome"], "undeliverable");
    a.shutdown();
    a.start();
    assert_eq!(a.call_id("live", args), accepted);
    assert_eq!(count(&b, "select count(*) from dh_inbound"), 3);
}

#[test]
fn standalone_one_shot_waits_through_approval_and_survives_worker_purge() {
    let (mut a, mut b) = pair();
    let target = peer_agent(&mut b);
    projects(&b);
    a.start();
    b.start();
    see(&a, "beta", &target);
    let created = ctl(
        &a,
        &[
            "spawn",
            "reviewer",
            "--node",
            "beta",
            "--project",
            "api",
            "--one-shot",
            "--body",
            r#"ask:{"message":"Need an answer","request_id":"question"}"#,
        ],
    );
    let id = created["agent_id"].as_str().unwrap();
    let pending = b.wait(id, |s| s.waiting_on.as_deref() == Some("human"));
    a.shutdown();
    b.ok(json!({"op":"respond","approval_id":pending.approval_id,"action":"accept"}));
    let completed = b.wait(id, |s| s.task_outcome == "completed");
    b.wait_purgeable(id);
    b.ok(json!({"op":"purge","target":id}));
    assert_eq!(
        count(
            &b,
            "select count(*) from dh_sources where retained is not null"
        ),
        1
    );
    a.start();
    let result = ctl(&a, &["wait", id, "--until", "completed", "--timeout", "12"]);
    assert_eq!(result["members"][0]["outcome"], "completed", "{result}");
    assert_eq!(
        result["members"][0]["output"]["text"],
        json!(completed.result)
    );
    until(
        &b,
        "select count(*) from dh_sources where retained is not null",
        0,
    );
    let direct = ctl(
        &a,
        &[
            "spawn",
            "reviewer",
            "--node",
            "beta",
            "--project",
            "api",
            "--one-shot",
            "--body",
            "reply:direct",
            "--wait",
            "--timeout",
            "12",
        ],
    );
    assert_eq!(
        direct["members"][0]["output"]["text"], "reply:direct",
        "{direct}"
    );
}

#[test]
fn closed_collection_does_not_cancel_offline_work() {
    let (mut a, mut b) = pair();
    let target = peer_agent(&mut b);
    a.start();
    let accepted = a.ok(json!({"op":"batch","join":{},"operations":[
        {"op":"send","target":target,"body":"reply:late","request_id":"late"}]}));
    let join = accepted["join"]["join_id"].as_str().unwrap();
    ctl(&a, &["batch", "--close-join", join]);
    assert_eq!(
        ctl(&a, &["read", &format!("join:{join}")])["state"],
        "cancelled"
    );
    a.shutdown();
    b.start();
    a.start();
    let id = accepted["results"][0]["message_id"].as_str().unwrap();
    let late = ctl(&a, &["wait", "--message", id, "--timeout", "12"]);
    assert_eq!(late["result"]["output"]["text"], "reply:late", "{late}");
    until(&a, "select count(*) from dh_collect", 0);
    assert_eq!(
        count(&b, "select count(*) from dh_sources where closed=1"),
        1
    );
    assert_eq!(
        ctl(&a, &["read", &format!("join:{join}")])["state"],
        "cancelled"
    );
}

#[test]
fn hosted_collection_has_one_wake_and_one_copy_of_overflow() {
    let (mut a, mut b) = pair();
    let lead = peer_agent(&mut a);
    let target = peer_agent(&mut b);
    a.start();
    b.start();
    see(&a, "beta", &target);
    let args = json!({"request_id":"fan","join":{},"operations":[
        {"op":"send","target":target,"body":"join-output:overflow","delay_seconds":1,"request_id":"letter"}]});
    let accepted = remote_tool(&a, &lead, "hive_batch", args.clone());
    let join = accepted["join"]["join_id"].as_str().unwrap();
    until(
        &a,
        "select count(*) from messages where kind='join_result' and state='completed'",
        1,
    );
    assert_eq!(remote_tool(&a, &lead, "hive_batch", args), accepted);
    let result = ctl(&a, &["read", &format!("join:{join}")]);
    let overflow = result["members"][0]["output"]["read_target"]
        .as_str()
        .expect("over 64 KiB should be copied to a local artifact");
    assert!(overflow.contains(".1.f."), "{overflow}");
    b.shutdown();
    let mut offset = 0;
    let mut full = String::new();
    loop {
        let page = ctl(
            &a,
            &[
                "output",
                overflow.strip_prefix("artifact:").unwrap(),
                "--offset",
                &offset.to_string(),
                "--limit",
                "65536",
            ],
        );
        full.push_str(page["text"].as_str().unwrap());
        if page["eof"] == true {
            break;
        }
        let next = page["next_offset"].as_u64().unwrap();
        assert!(next > offset);
        offset = next;
    }
    assert_eq!(
        serde_json::from_str::<Value>(&full).unwrap()["text"],
        "🙂".repeat(32769) + "tail"
    );
    b.start();
    assert_eq!(
        count(&a, "select count(*) from messages where kind='join_result'"),
        1
    );
    until(
        &b,
        "select count(*) from dh_sources where retained is not null",
        0,
    );
    assert_eq!(count(&b, "select count(*) from dh_outcomes"), 0);
}

#[test]
fn restart_seals_the_original_token_and_never_starts_a_missing_slot() {
    let (mut a, mut b) = pair();
    let target = peer_agent(&mut b);
    projects(&b);
    a.start();
    b.start();
    see(&a, "beta", &target);
    let args = json!({"op":"batch","per_operation":true,"join":{},"operations":[
        {"op":"spawn","node":"beta","project":"api","role":"reviewer","body":"hold","one_shot":true,"request_id":"bound"},
        {"op":"spawn","node":"beta","project":"missing","role":"reviewer","body":"bad","request_id":"unstarted"}]});
    let accepted = a.call_id("resume", args.clone());
    let worker = accepted["results"][0]["agent_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{accepted}"));
    let message = accepted["results"][0]["message_id"].clone();
    b.wait(worker, |s| s.state == "running");
    a.shutdown();
    // Recreate the state just before two handoffs. The first Apply committed
    // on the worker but its return was lost. The second never got a token.
    db(&a).execute_batch("BEGIN;
        DELETE FROM dh_collect;
        UPDATE dh_operations SET response=NULL,recipient=NULL,message=NULL WHERE id=(SELECT operation FROM dh_slots WHERE position=0);
        UPDATE dh_slots SET result=NULL,operation=CASE WHEN position=0 THEN operation END;
        UPDATE join_members SET outcome='pending',reason=NULL,target='node:2',message_id='slot:test.' || position;
        COMMIT;").unwrap();
    a.start();
    until(&a, "select count(*) from dh_slots where result is null", 0);
    let retry = a.call_id("resume", args.clone());
    assert_eq!(retry["results"][0]["agent_id"], worker, "{retry}");
    assert_eq!(retry["results"][0]["message_id"], message);
    assert_eq!(retry["results"][1]["error"]["code"], "not_started");
    b.ok(json!({"op":"terminate","target":worker}));
    let result = wait_join(&a, &accepted);
    assert_eq!(result["members"][1]["reason"], "not_started", "{result}");
    assert_eq!(result["members"][0]["outcome"], "undeliverable");
    until(&b, "select count(*) from dh_sources where closed=1", 1);
    until(&a, "select count(*) from dh_collect", 0);
    a.shutdown();
    let events = crate::logging::records(&a);
    for event in ["recovery.remote_not_started", "recovery.remote_unconfirmed"] {
        let recovered: Vec<_> = events.iter().filter(|e| e["event"] == event).collect();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0]["count"], 1);
    }
    // Repeat the close after losing the first acknowledgement.
    db(&a)
        .execute(
            "INSERT INTO dh_collect(key,peer,join_id,position,phase)
        SELECT operation,peer,join_id,member,'close' FROM dh_slots WHERE position=0",
            [],
        )
        .unwrap();
    a.start();
    until(&a, "select count(*) from dh_collect", 0);
    assert_eq!(a.call_id("resume", args), retry);
    assert_eq!(count(&b, "select count(*) from dh_inbound"), 1);
}

#[test]
fn standalone_hosted_completion_has_one_wake_after_an_offline_interval() {
    let (mut a, mut b) = pair();
    let lead = peer_agent(&mut a);
    let target = peer_agent(&mut b);
    projects(&b);
    a.start();
    b.start();
    see(&a, "beta", &target);
    let args = json!({"node":"beta","project":"api","role":"reviewer","body":"reply:first","request_id":"standalone"});
    let receipt = remote_tool(&a, &lead, "hive_spawn", args.clone());
    let child = receipt["agent_id"].as_str().unwrap();
    b.settled(child);
    assert_eq!(
        count(&a, "select count(*) from messages where kind='join_result'"),
        0
    );
    a.shutdown();
    b.ok(json!({"op":"complete","target":child,"body":"final evidence"}));
    b.wait_purgeable(child);
    b.ok(json!({"op":"purge","target":child}));
    a.start();
    until(
        &a,
        "select count(*) from messages where kind='join_result' and state='completed'",
        1,
    );
    assert_eq!(remote_tool(&a, &lead, "hive_spawn", args), receipt);
    assert_eq!(
        count(
            &a,
            "select count(*) from messages where kind='join_result' and body like '%final evidence%'"
        ),
        1
    );
    until(&b, "select count(*) from dh_sources where closed=1", 1);
}

#[test]
fn mixed_admission_errors_and_offline_spawns_have_final_replayable_results() {
    let (mut a, mut b, mut c, operator) = (
        Harness::new(),
        Harness::new(),
        Harness::new(),
        Harness::new(),
    );
    enroll(&[
        (&a, "alpha"),
        (&b, "beta"),
        (&c, "gamma"),
        (&operator, "master"),
    ]);
    let local = peer_agent(&mut a);
    let online = peer_agent(&mut b);
    let _offline = peer_agent(&mut c);
    projects(&b);
    projects(&c);
    a.start();
    b.start();
    see(&a, "beta", &online);
    let batch = json!({"op":"batch","per_operation":true,"join":{},"operations":[
        {"op":"send","target":local,"body":null,"request_id":"bad"},
        {"op":"spawn","role":"reviewer","node":"gamma","project":"api","body":"never","request_id":"off"},
        {"op":"send","target":online,"body":"reply:accepted","request_id":"ok"},
        {"op":"send","target":local,"body":"no file","attachments":["/absent-attachment"],"request_id":"missing"},
        {"op":"send","target":local,"body":"reply:local","request_id":"good"}
    ]});
    let first = a.call_id("independent", batch.clone());
    assert!(
        first["results"][0]["error"]["message"].is_string(),
        "{first}"
    );
    assert!(
        first["results"][3]["error"]["message"].is_string(),
        "{first}"
    );
    assert_eq!(
        first["results"][1]["error"]["code"], "not_started",
        "{first}"
    );
    let done = wait_join(&a, &first);
    assert_eq!(done["members"][2]["output"]["text"], "reply:accepted");
    assert_eq!(done["members"][4]["output"]["text"], "reply:local");
    c.start();
    assert_eq!(a.call_id("independent", batch), first);
    assert_eq!(count(&c, "select count(*) from dh_inbound"), 0);
}

#[test]
fn standalone_agent_can_complete_while_its_reusable_worker_is_offline() {
    let (mut a, mut b) = pair();
    let lead = peer_agent(&mut a);
    let target = peer_agent(&mut b);
    projects(&b);
    a.start();
    b.start();
    see(&a, "beta", &target);
    let launched = remote_tool(
        &a,
        &lead,
        "hive_spawn",
        json!({"project":"api","node":"beta","role":"reviewer","body":"reply:idle","request_id":"standalone"}),
    );
    let child = launched["agent_id"].as_str().unwrap();
    b.settled(child);
    b.shutdown();
    a.ok(json!({"op":"send","target":lead,"body":"complete"}));
    a.wait(&lead, |s| s.task_outcome == "completed");
    assert_eq!(
        count(&a, "select count(*) from dh_collect where phase='close'"),
        1
    );
    b.start();
    until(&b, "select count(*) from dh_sources where closed=1", 1);
    assert_eq!(b.status(child).task_outcome, "open");
    assert_eq!(
        count(&a, "select count(*) from messages where kind='join_result'"),
        0
    );
}

#[test]
fn failed_reusable_remote_startup_notifies_the_lead_once() {
    let (mut a, mut b) = pair();
    let lead = peer_agent(&mut a);
    let target = peer_agent(&mut b);
    projects(&b);
    a.start();
    b.start();
    see(&a, "beta", &target);
    remote_tool(
        &a,
        &lead,
        "hive_spawn",
        json!({"project":"api","node":"beta","role":"reviewer","body":"fail","request_id":"standalone"}),
    );
    until(
        &a,
        "select count(*) from messages where kind='join_result' and state='completed'",
        1,
    );
    assert_eq!(
        count(
            &a,
            "select count(*) from join_members where outcome='failed'"
        ),
        1
    );
    assert_eq!(count(&b, "select count(*) from dh_outcomes"), 0);
    until(&b, "select count(*) from dh_sources where closed=1", 1);
    a.ok(json!({"op":"send","target":lead,"body":"complete"}));
    a.wait(&lead, |s| s.task_outcome == "completed");
}

#[test]
fn missing_artifact_settles_without_breaking_mail() {
    broken_artifact(None);
}
#[test]
fn equal_length_corruption_settles_without_breaking_mail() {
    broken_artifact(Some(false));
}
#[test]
fn incomplete_final_character_settles_without_breaking_mail() {
    broken_artifact(Some(true));
}
fn broken_artifact(corrupt_tail: Option<bool>) {
    let (mut a, mut b) = pair();
    let target = peer_agent(&mut b);
    a.start();
    b.start();
    see(&a, "beta", &target);
    let accepted=a.ok(json!({"op":"batch","join":{},"operations":[
        {"op":"send","target":target,"body":"join-output:overflow","delay_seconds":3,"request_id":"missing"}]}));
    until(
        &a,
        "select count(*) from dh_outbox where state='accepted'",
        1,
    );
    a.shutdown();
    until(
        &b,
        "select count(*) from artifacts where join_id is not null",
        1,
    );
    let file: String = db(&b)
        .query_row(
            "select id from artifacts where join_id is not null",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let path = b.root.join("runtime/output").join(format!("{file}.json"));
    if let Some(tail) = corrupt_tail {
        let mut contents = fs::read(&path).unwrap();
        if tail {
            *contents.last_mut().unwrap() = 0xc3;
        } else {
            contents[0] = 0xff;
        }
        fs::write(path, contents).unwrap();
    } else {
        fs::remove_file(path).unwrap();
    }
    a.start();
    let result = wait_join(&a, &accepted);
    let member = &result["members"][0];
    assert_eq!(member["outcome"], "failed");
    assert_eq!(member["reason"], "artifact_unavailable");
    assert!(member["output_partial"].as_bool().unwrap());
    assert_eq!(member["output"]["text"].as_str().unwrap().len(), 65536);
    assert!(member["output"].get("read_target").is_none());
    let ok = ctl(
        &a,
        &[
            "send",
            &target,
            "--body",
            "reply:still here",
            "--wait",
            "--timeout",
            "12",
        ],
    );
    assert_eq!(ok["result"]["output"]["text"], "reply:still here");
}

#[test]
fn rejection_after_close_does_not_change_the_cancelled_snapshot() {
    let (mut a, mut b) = pair();
    let target = peer_agent(&mut b);
    a.start();
    let accepted = a.ok(json!({"op":"batch","join":{},"operations":[
        {"op":"send","target":target,"body":"reply:late","request_id":"late"}]}));
    let id = accepted["join"]["join_id"].as_str().unwrap();
    ctl(&a, &["batch", "--close-join", id]);
    let cancelled = ctl(&a, &["read", &format!("join:{id}")]);
    a.shutdown();
    b.start();
    b.ok(json!({"op":"terminate","target":target}));
    a.start();
    until(
        &a,
        "select count(*) from dh_outbox where state='rejected'",
        1,
    );
    assert_eq!(ctl(&a, &["read", &format!("join:{id}")]), cancelled);
}

#[test]
fn reusable_remote_redirect_does_not_end_collection_at_startup() {
    let (mut a, mut b) = pair();
    let lead = peer_agent(&mut a);
    let target = peer_agent(&mut b);
    projects(&b);
    a.start();
    b.start();
    see(&a, "beta", &target);
    let launched = remote_tool(
        &a,
        &lead,
        "hive_spawn",
        json!({"project":"api","node":"beta","role":"reviewer","body":"hold","request_id":"child"}),
    );
    let worker = launched["agent_id"].as_str().unwrap();
    b.wait(worker, |s| s.state == "running" && s.turn_id.is_some());
    remote_tool(
        &a,
        &lead,
        "hive_send",
        json!({"target":worker,"mode":"redirect","body":"complete","request_id":"redirect"}),
    );
    b.wait(worker, |s| s.task_outcome == "completed");
    until(
        &a,
        "select count(*) from messages where kind='join_result' and state='completed'",
        1,
    );
    assert_eq!(
        count(
            &a,
            "select count(*) from messages where kind='join_result' and body like '%reviewed and tested%'"
        ),
        1
    );
    assert_eq!(
        count(
            &a,
            "select count(*) from join_members where outcome='completed'"
        ),
        1
    );
}

#[test]
fn reusable_remote_fallback_does_not_lose_later_completion() {
    let mut a = Harness::new();
    let mut b = Harness::builder(Provider::Codex)
        .auth_group("plans", &["main", "second"])
        .build();
    let master = Harness::new();
    enroll(&[(&a, "alpha"), (&b, "beta"), (&master, "master")]);
    let lead = peer_agent(&mut a);
    let target = peer_agent(&mut b);
    projects(&b);
    b.edit_config(|cfg| cfg["roles"]["reviewer"]["auth"] = json!("plans"));
    b.set_scenario(Provider::Codex, json!({"quota_body":"reply:cutoff"}));
    a.start();
    b.start();
    see(&a, "beta", &target);
    let launched = remote_tool(
        &a,
        &lead,
        "hive_spawn",
        json!({"project":"api","node":"beta","role":"reviewer","body":"reply:cutoff","request_id":"child"}),
    );
    let worker = launched["agent_id"].as_str().unwrap();
    b.wait(worker, |s| s.auth == "second" && s.state == "idle");
    b.settled(worker);
    assert_eq!(
        count(
            &b,
            "select count(*) from messages where kind='continuation'"
        ),
        1
    );
    b.ok(json!({"op":"complete","target":worker,"body":"after cutoff"}));
    until(
        &a,
        "select count(*) from messages where kind='join_result' and state='completed'",
        1,
    );
    assert_eq!(
        count(
            &a,
            "select count(*) from messages where kind='join_result' and body like '%after cutoff%'"
        ),
        1
    );
}

#[test]
fn one_shot_lead_does_not_wait_for_a_reusable_standalone_worker() {
    let (mut a, mut b) = pair();
    let target = peer_agent(&mut b);
    projects(&b);
    a.start();
    b.start();
    see(&a, "beta", &target);
    let request = json!({"name":"hive_spawn","arguments":{"project":"api","node":"beta","role":"reviewer","body":"reply:ready","request_id":"child"}});
    let started=a.ok(json!({"op":"spawn","role":"implementor","one_shot":true,"cwd":a.tmp.path().canonicalize().unwrap(),"body":format!("tool:{request}")}));
    let lead = started["agent_id"].as_str().unwrap();
    a.wait(lead, |s| s.task_outcome == "completed");
    until(&b, "select count(*) from dh_sources where closed=1", 1);
    assert_eq!(
        count(&a, "select count(*) from messages where kind='join_result'"),
        0
    );
    assert_eq!(count(&b, "select count(*) from task_turns"), 0);
}

#[test]
fn later_interruption_does_not_end_a_reusable_delegation() {
    let (mut a, mut b) = pair();
    let lead = peer_agent(&mut a);
    let target = peer_agent(&mut b);
    projects(&b);
    a.start();
    b.start();
    see(&a, "beta", &target);
    let launched = remote_tool(
        &a,
        &lead,
        "hive_spawn",
        json!({"project":"api","node":"beta","role":"reviewer","body":"reply:ready","request_id":"child"}),
    );
    let worker = launched["agent_id"].as_str().unwrap();
    b.settled(worker);
    b.ok(json!({"op":"send","target":worker,"body":"hold"}));
    b.wait(worker, |s| s.state == "running" && s.turn_id.is_some());
    b.ok(json!({"op":"interrupt","target":worker}));
    b.settled(worker);
    b.ok(json!({"op":"send","target":worker,"body":"complete"}));
    b.wait(worker, |s| s.task_outcome == "completed");
    until(
        &a,
        "select count(*) from messages where kind='join_result' and state='completed'",
        1,
    );
    assert_eq!(
        count(&a, "select count(*) from messages where kind='join_result'"),
        1
    );
    assert_eq!(
        count(
            &a,
            "select count(*) from join_members where outcome='completed'"
        ),
        1
    );
}

#[test]
fn failed_release_is_observable_and_recovers_without_a_second_delivery() {
    let (mut a, mut b) = pair();
    let target = peer_agent(&mut b);
    a.start();
    b.start();
    see(&a, "beta", &target);
    db(&b).execute_batch("CREATE TRIGGER fail_release BEFORE UPDATE OF closed ON dh_sources BEGIN SELECT RAISE(ABORT,'private-fault-text'); END;").unwrap();
    let accepted = a.ok(json!({"op":"batch","join":{},"operations":[
        {"op":"send","target":target,"body":"reply:done","request_id":"retry-close"}]}));
    let result = wait_join(&a, &accepted);
    assert_eq!(result["members"][0]["outcome"], "completed");
    let log =
        |f: &Harness| fs::read_to_string(f.root.join("runtime/logs/hive-daemon.jsonl")).unwrap();
    let wait = |event: &str| {
        support::wait::wait_until(
            support::wait::TEST_TIMEOUT,
            support::wait::POLL_INTERVAL,
            "collection diagnostic",
            || log(&a).contains(event).then_some(()),
        );
    };
    wait("federation.collection_retry");
    db(&b).execute_batch("DROP TRIGGER fail_release").unwrap();
    until(&a, "select count(*) from dh_collect", 0);
    wait("federation.collection_restored");
    assert_eq!(
        count(&b, "select count(*) from dh_sources where closed=1"),
        1
    );
    b.shutdown();
    assert!(!log(&b).contains("private-fault-text"));
    let events = crate::logging::records(&b);
    assert!(
        events
            .iter()
            .any(|e| e["event"] == "federation.lookup_failed"
                && e["phase"] == "release"
                && e["decision"] == "read_failed"
                && e["attempt"] == 1)
    );
}

#[test]
fn standalone_partial_results_and_close_use_the_origin_join() {
    let mut a = Harness::new();
    a.start();
    let local = a.spawn("reply:ready");
    a.settled(&local);
    let args = json!({"op":"batch","per_operation":true,"join":{},"operations":[
        {"op":"send","target":local,"body":"hold","request_id":"good"},
        {"op":"send","target":local,"body":null,"request_id":"bad"},
        {"op":"spawn","node":"beta","project":"api","role":"reviewer","body":"work","request_id":"remote"}]});
    let mut remote = args["operations"][2].clone();
    let mut atomic = json!({"op":"batch","operations":[remote]});
    a.expect_err(atomic.clone(), "unsupported_operation");
    atomic["per_operation"] = json!(false);
    a.expect_err(atomic, "unsupported_operation");
    remote.as_object_mut().unwrap().remove("request_id");
    a.expect_err(remote, "unsupported_operation");
    let value = a.call_id("mixed", args.clone());
    assert!(value["results"][0]["message_id"].is_string(), "{value}");
    assert!(value["results"][1]["error"].is_object(), "{value}");
    assert_eq!(
        value["results"][2]["error"]["code"], "unsupported_operation",
        "{value}"
    );
    assert_eq!(a.call_id("mixed", args), value);
    let id = value["join"]["join_id"].as_str().unwrap();
    ctl(&a, &["batch", "--close-join", id]);
    assert_eq!(
        ctl(&a, &["read", &format!("join:{id}")])["state"],
        "cancelled"
    );
    a.ok(json!({"op":"batch","per_operation":false,"operations":[
        {"op":"send","target":local,"body":"reply:ok","request_id":"another"}]}));
    a.ok(json!({"op":"terminate","target":local}));
}

#[test]
fn mesh_batch_rejects_bad_fields_before_opening_attachments() {
    let (mut a, mut b) = pair();
    let target = peer_agent(&mut b);
    a.start();
    let invalid = json!({"op":"batch","per_operation":true,"operations":[
        {"op":"spawn","role":"reviewer","node":"bad alias","project":"api","body":"work",
        "attachments":["/absent-private-canary"],"request_id":"bad-node"}]});
    let result = a.call_id("bad-destination", invalid);
    assert_eq!(result["results"][0]["error"]["field"], "/node", "{result}");
    let bad = json!({"op":"send","target":target,"body":null,"attachments":["/absent-private-canary"],"request_id":"bad"});
    let mut args = json!({"op":"batch","join":{},"operations":[bad]});
    let result = a.call_id("bad-body", args.clone());
    assert_eq!(result["error"]["field"], "/operations/0/body", "{result}");
    assert!(!result.to_string().contains("private-canary"));
    args["operations"][0]["mode"] = json!(42);
    let result = a.call_id("bad-mode", args);
    assert_eq!(result["error"]["field"], "/operations/0/mode", "{result}");
    assert_eq!(count(&a, "select count(*) from dh_outbox"), 0);
    let sender = a.spawn("reply:ready");
    a.settled(&sender);
    let result = hosted(
        &a,
        &sender,
        "hive_batch",
        json!({"join":{},"per_operation":true,"request_id":"self-batch",
        "operations":[{"op":"send","target":sender,"body":"self","request_id":"myself"}]}),
        false,
    );
    assert!(
        result["error"]["field"]
            .as_str()
            .unwrap()
            .ends_with("/operations/0/target"),
        "{result}"
    );
}
