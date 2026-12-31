//! A real private two-daemon mesh. Both provider executables are the runtime mocks.
use super::*;
use std::net::TcpListener;
mod collection;
mod mesh;

pub(super) fn ctl(f: &Harness, args: &[&str]) -> Value {
    let mut command = support::command(cli_binary());
    if !matches!(
        args,
        [
            "federation",
            "init" | "keygen" | "admit" | "update" | "roster" | "retire",
            ..
        ]
    ) {
        command.arg("--state-dir").arg(&f.root);
    }
    let result = command.args(args).output().unwrap();
    assert!(
        result.status.success(),
        "{}: {} {}",
        args[0],
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

pub(super) fn pair() -> (Harness, Harness) {
    let (a, b, _) = network();
    (a, b)
}
fn network() -> (Harness, Harness, Harness) {
    let c = Harness::new();
    let a = Harness::new();
    let b = Harness::new();
    enroll(&[(&a, "alpha"), (&b, "beta"), (&c, "master")]);
    (a, b, c)
}
pub(super) fn enroll(nodes: &[(&Harness, &str)]) {
    let a = nodes[0].0;
    let home = a.tmp.path().canonicalize().unwrap();
    let ledger = home.join("authority");
    let ledger = ledger.to_str().unwrap();
    let roster = home.join("roster.json");
    let roster = roster.to_str().unwrap();
    let key = ctl(a, &["federation", "init", "--authority", ledger]);
    let addresses: Vec<_> = nodes
        .iter()
        .map(|_| TcpListener::bind("127.0.0.1:0").unwrap())
        .collect();
    for (i, &(f, alias)) in nodes.iter().enumerate() {
        let dir = f.tmp.path().canonicalize().unwrap().join("identity");
        let cert = ctl(
            f,
            &["federation", "keygen", "--identity", dir.to_str().unwrap()],
        );
        let addr = addresses[i].local_addr().unwrap().to_string();
        let mut args = vec![
            "federation",
            "admit",
            "--authority",
            ledger,
            "--certificate",
            cert["certificate"].as_str().unwrap(),
            "--alias",
            alias,
            "--address",
            &addr,
        ];
        if i + 1 == nodes.len() {
            args.push("--operator");
        }
        ctl(a, &args);
    }
    ctl(
        a,
        &[
            "federation",
            "roster",
            "--authority",
            ledger,
            "--out",
            roster,
        ],
    );
    for &(f, _) in nodes {
        let dir = f.tmp.path().canonicalize().unwrap().join("identity");
        ctl(
            f,
            &[
                "federation",
                "join",
                "--roster",
                roster,
                "--authority-key",
                key["authority_key"].as_str().unwrap(),
                "--identity",
                dir.to_str().unwrap(),
            ],
        );
    }
}

#[test]
fn signed_roster_reaches_a_running_peer_and_a_returning_member() {
    let (mut a, mut b, mut c) = network();
    let home = a.tmp.path().canonicalize().unwrap();
    let authority = home.join("authority");
    let roster = home.join("updated.json");
    b.start();
    ctl(
        &a,
        &[
            "federation",
            "update",
            "--authority",
            authority.to_str().unwrap(),
            "--slot",
            "1",
            "--alias",
            "renamed",
        ],
    );
    ctl(
        &a,
        &[
            "federation",
            "roster",
            "--authority",
            authority.to_str().unwrap(),
            "--out",
            roster.to_str().unwrap(),
        ],
    );
    ctl(
        &a,
        &[
            "federation",
            "refresh",
            "--roster",
            roster.to_str().unwrap(),
        ],
    );
    a.start();
    let converged = |f: &Harness| {
        support::wait::wait_until(
            support::wait::TEST_TIMEOUT,
            support::wait::POLL_INTERVAL,
            "new roster installed and traffic resumed",
            || {
                let view = ctl(f, &["nodes"]);
                (view["nodes"][0]["alias"] == "renamed" && view["nodes"][0]["online"] == true)
                    .then_some(())
            },
        );
    };
    converged(&b);
    c.start();
    converged(&c);
    b.shutdown();
    let events = crate::logging::records(&b);
    let installed: Vec<_> = events
        .iter()
        .filter(|e| e["event"] == "federation.roster_installed")
        .collect();
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0]["count"], 3);
    assert!(installed[0]["sequence"].as_i64().unwrap() > 1);
    assert_eq!(ctl(&b, &["nodes"])["nodes"][0]["alias"], "renamed");
    c.shutdown();
    a.shutdown();
}

fn peer_agent(f: &mut Harness) -> String {
    f.start();
    let id = f.spawn("reply:ready");
    assert!(id.starts_with("dh1."), "{id}");
    f.settled(&id);
    let status = f.ok(json!({"op":"status","target":id}));
    let finished = &status["agent"]["last_finished_turn"]["turn"];
    let events = f.ok(json!({"op":"read","target":id}));
    let started = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["type"] == "turn_started")
        .unwrap();
    assert!(
        finished.as_str().is_some_and(|t| t.contains(".t.")),
        "{finished}"
    );
    assert_eq!(&started["data"]["turn_id"], finished);
    assert!(
        started["data"]["message_id"]
            .as_str()
            .unwrap()
            .contains(".m.")
    );
    f.shutdown();
    id
}

fn see(f: &Harness, alias: &str, id: &str) {
    support::wait::wait_until(
        support::wait::TEST_TIMEOUT,
        support::wait::POLL_INTERVAL,
        "visible peer",
        || {
            if !ctl(f, &["nodes"])["nodes"]
                .as_array()?
                .iter()
                .any(|n| n["alias"] == alias && n["online"] == true)
            {
                return None;
            }
            let rows = f.ok(json!({"op":"agents","node":alias}));
            (rows["agents"][0]["id"] == id && rows["agents"][0]["online"] == true).then_some(())
        },
    );
    let status = ctl(f, &["status", id]);
    assert_eq!(status["agent"]["id"], id);
    assert_eq!(status["agent"]["node"], alias);
    assert_eq!(status["agent"]["cached"], false);
    assert!(status["agent"]["queued"].is_u64());
    assert!(status["agent"]["steering_supported"].is_boolean());
    assert!(status["agent"]["task_outcome"].is_string());
    assert_eq!(status["remote"], true);
    assert!(status["agent"].get("cwd").is_none());
}

#[test]
fn two_owners_agree_on_addresses_and_replace_disconnected_snapshots() {
    let (mut a, mut b) = pair();
    let first = peer_agent(&mut a);
    let second = peer_agent(&mut b);
    a.start();
    b.start();
    see(&a, "beta", &second);
    see(&b, "alpha", &first);
    let tree = a.ok(json!({"op":"tree","root":first}));
    assert!(
        tree["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["alias"] == "beta")
    );
    assert!(
        tree["agents"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["remote"] != true)
    );
    assert_eq!(
        ctl(&a, &["agents", "--limit", "1"])["next_directory_after"],
        first
    );
    assert_eq!(
        ctl(&a, &["agents", "--directory-after", &first])["agents"][0]["id"],
        second
    );
    b.shutdown();
    let started = std::time::Instant::now();
    let scoped = a.ok(json!({"op":"tree","root":first,"after":tree["version"],"wait_ms":25000}));
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    assert_eq!(scoped["nodes"][1]["online"], false, "{scoped}");
    let cached = ctl(&a, &["status", &second]);
    assert_eq!(cached["remote"], true, "{cached}");
    assert_eq!(cached["agent"]["cached"], true);
    assert_eq!(ctl(&a, &["agents", "--node", "beta"])["cached"], true);
    assert_eq!(cached["agent"]["stale"], true, "{cached}");
    assert_eq!(cached["agent"]["online"], false, "{cached}");
    for args in [&["nodes"][..], &["federation", "doctor"][..]] {
        let rows = ctl(&b, args);
        assert_eq!(rows["nodes"][0]["online"], false, "{rows}");
        assert_eq!(rows["nodes"][0]["stale"], true, "{rows}");
    }
    b.start();
    b.ok(json!({"op":"terminate","target":second}));
    see(&b, "alpha", &first);
    support::wait::wait_until(
        support::wait::TEST_TIMEOUT,
        support::wait::POLL_INTERVAL,
        "ended agents leave the active directory",
        || {
            let rows = a.ok(json!({"op":"agents","node":"beta"}));
            (rows["agents"] == json!([])).then_some(())
        },
    );
    assert_eq!(
        a.ok(json!({"op":"status","target":second}))["agent"]["ended"],
        true
    );
    b.shutdown();
    a.shutdown();
}

#[test]
fn disconnected_send_resumes_exactly_one_external_call() {
    let (mut a, mut b) = pair();
    let target = peer_agent(&mut b);
    a.start();
    b.start();
    see(&a, "beta", &target);
    b.shutdown();
    let id = Uuid::new_v4().to_string();
    let args = json!({"op":"send","target":target,"body":"reply:confirmed","attachments":[]});
    for mode in ["steer", "redirect"] {
        assert!(a.call(json!({"op":"send","target":target,"body":"must not queue","mode":mode}))["error"].is_object());
    }
    let receipt = a.call_id(&id, args.clone());
    assert_eq!(receipt["delivery_state"], "queued_remote", "{receipt}");
    assert_eq!(a.call_id(&id, args.clone()), receipt);
    assert!(
        a.call_id(&id, json!({"op":"send","target":target,"body":"changed"}))["error"].is_object()
    );
    let message = receipt["message_id"].as_str().unwrap();
    let request = json!({"op":"message_result","message_id":message});
    assert_eq!(a.ok(request.clone())["outcome"], "pending");
    remote_receipts(&a, &target, message);
    a.shutdown();
    b.start();
    a.start();
    see(&a, "beta", &target);
    let result = ctl(&a, &["wait", "--message", message, "--timeout", "10"]);
    assert_eq!(result["outcome"], "replied", "{result}");
    assert_eq!(result["result"]["message_id"], message);
    assert!(
        result["result"]["turn_id"]
            .as_str()
            .is_some_and(|id| id.contains(".t.")),
        "{result}"
    );
    assert!(result["result"].get("thread_id").is_none());
    assert_eq!(a.call_id(&id, args), receipt);
    let mailbox = b.ok(json!({"op":"messages","target":target}));
    assert_eq!(
        mailbox["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["id"] == message)
            .count(),
        1,
        "{mailbox}"
    );
    let later = ctl(
        &a,
        &[
            "send",
            &target,
            "--body",
            "reply:second",
            "--wait",
            "--timeout",
            "10",
        ],
    );
    assert_eq!(later["outcome"], "replied", "{later}");
    assert_ne!(later["message_id"], message);
    assert_eq!(
        a.ok(request.clone())["turn_id"],
        result["result"]["turn_id"]
    );
    b.shutdown();
    {
        let db = rusqlite::Connection::open(b.root.join("runtime/runtime.sqlite")).unwrap();
        db.execute_batch("UPDATE deliveries SET call_expired=1 WHERE message_id IN (SELECT message FROM dh_inbound); DELETE FROM call_results WHERE message_id IN (SELECT message FROM dh_inbound)").unwrap();
    }
    b.start();
    see(&a, "beta", &target);
    a.expect_err(request, "result_expired");
}

pub(super) fn remote_tool(f: &Harness, agent: &str, name: &str, args: Value) -> Value {
    hosted(f, agent, name, args, true)
}
pub(super) fn hosted(f: &Harness, agent: &str, name: &str, args: Value, success: bool) -> Value {
    let body = format!("tool:{}", json!({"name":name,"arguments":args}));
    let result = ctl(
        f,
        &["send", agent, "--body", &body, "--wait", "--timeout", "10"],
    );
    let reply: Value =
        serde_json::from_str(result["result"]["output"]["text"].as_str().unwrap()).unwrap();
    assert_eq!(reply["success"], success, "{reply}");
    serde_json::from_str(reply["text"].as_str().unwrap()).unwrap()
}

fn received(f: &Harness, agent: &str, sender: &str, body: &str) -> Value {
    support::wait::wait_until(
        support::wait::TEST_TIMEOUT,
        support::wait::POLL_INTERVAL,
        "peer input",
        || {
            let rows = f.ok(json!({"op":"messages","target":agent}));
            rows["messages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["sender"] == sender && m["body"] == body)
                .cloned()
        },
    )
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "The same live hosted exchange spans operator loss and terminal notification"
)]
fn hosted_exchange_survives_operator_outage_and_tracks_terminal_failure() {
    let (mut a, mut b, mut master) = network();
    let left = peer_agent(&mut a);
    let right = peer_agent(&mut b);
    a.start();
    b.start();
    master.start();
    see(&a, "beta", &right);
    see(&b, "alpha", &left);
    see(&master, "beta", &right);
    for origin in [&a, &master] {
        check_remote_status_input(origin, &right);
    }
    let large = ctl(
        &a,
        &[
            "send",
            &right,
            "--body",
            "join-output:utf8",
            "--wait",
            "--timeout",
            "10",
        ],
    );
    let artifact = large["result"]["output"]["artifact"]["id"]
        .as_str()
        .unwrap();
    let range = ctl(&a, &["output", artifact, "--limit", "64"]);
    assert_eq!(range["artifact_id"], artifact);
    let history = remote_tool(&a, &left, "hive_read", json!({"target":right}));
    let target = history["events"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|v| v["data"]["artifact"]["read_target"].as_str())
        .unwrap();
    let chunk = remote_tool(&a, &left, "hive_read", json!({"target":target,"limit":64}));
    assert_eq!(chunk["text"], range["text"]);
    assert!(
        range["text"]
            .as_str()
            .unwrap()
            .starts_with("{\"text\":\"🙂")
    );
    a.expect_err(
        json!({"op":"output","id":artifact,"offset":10}),
        "invalid_artifact_offset",
    );
    a.expect_err(
        json!({"op":"output","id":artifact,"offset":999_999_999}),
        "artifact_unavailable",
    );
    assert_eq!(
        a.ok(json!({"op":"agents","node":"beta"}))["agents"][0]["online"],
        true
    );
    assert!(master.call(json!({"op":"output","id":artifact}))["error"].is_object());
    assert!(
        master.call(json!({"op":"message_result","message_id":large["message_id"]}))["error"]
            .is_object()
    );
    master.shutdown();
    let sent = remote_tool(
        &a,
        &left,
        "hive_send",
        json!({"target":right,"body":"ping","request_id":"ping"}),
    );
    let input = received(&b, &right, &left, "ping");
    assert_eq!(sent["message_id"], input["id"]);
    received(&a, &left, &right, "pong");
    let failure = remote_tool(
        &a,
        &left,
        "hive_send",
        json!({"target":right,"body":"fail","request_id":"bad"}),
    );
    let notice = format!(
        "Remote delivery of {} ended with failed.",
        failure["message_id"].as_str().unwrap()
    );
    received(&a, &left, "hive", &notice);
    let history = remote_tool(&a, &left, "hive_messages", json!({"target":right}));
    assert_eq!(history["messages"][0]["outcome"], "failed", "{history}");
    b.shutdown();
    b.start();
    see(&a, "beta", &right);
    let rows = a.ok(json!({"op":"messages","target":left}));
    assert_eq!(
        rows["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["body"] == notice)
            .count(),
        1
    );
}

#[test]
fn live_retirement_settles_unattempted_mail_and_wakes_the_sender_once() {
    let (mut a, mut b, mut c) = network();
    let right = peer_agent(&mut b);
    a.start();
    let left = a.spawn("reply:ready");
    a.settled(&left);
    a.expect_err(json!({"op":"status","target":right}), "daemon_unavailable");
    // No directory entry has ever arrived. Only the stable public ID is known.
    let queued = remote_tool(
        &a,
        &left,
        "hive_send",
        json!({"target":right,"body":"ping","request_id":"pending"}),
    );
    assert_eq!(queued["delivery_state"], "queued_remote");
    let external = a.ok(json!({"op":"send","target":right,"body":"not delivered"}));
    let home = a.tmp.path().canonicalize().unwrap();
    let authority = home.join("authority");
    let roster = home.join("retired.json");
    ctl(
        &a,
        &[
            "federation",
            "retire",
            "--authority",
            authority.to_str().unwrap(),
            "--slot",
            "2",
        ],
    );
    ctl(
        &a,
        &[
            "federation",
            "roster",
            "--authority",
            authority.to_str().unwrap(),
            "--out",
            roster.to_str().unwrap(),
        ],
    );
    ctl(
        &c,
        &[
            "federation",
            "refresh",
            "--roster",
            roster.to_str().unwrap(),
        ],
    );
    c.start();
    let notice = format!(
        "Remote delivery of {} ended with undeliverable.",
        queued["message_id"].as_str().unwrap()
    );
    received(&a, &left, "hive", &notice);
    let result = a.ok(json!({"op":"message_result","message_id":external["message_id"]}));
    assert_eq!(result["delivery_state"], "undeliverable", "{result}");
    assert_eq!(result["outcome"], "cancelled");
    a.shutdown();
    a.start();
    assert_eq!(
        a.ok(json!({"op":"messages","target":left}))["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["body"] == notice)
            .count(),
        1
    );
    a.shutdown();
    c.shutdown();
}

#[test]
fn ended_target_rejects_queued_work_without_blocking_following_mail() {
    let (mut a, mut b) = pair();
    let first = peer_agent(&mut b);
    b.start();
    let second = b.spawn("reply:second");
    b.settled(&second);
    b.shutdown();
    a.start();
    b.start();
    see(&a, "beta", &first);
    let admitted = ctl(
        &a,
        &[
            "send",
            &first,
            "--body",
            "reply:admitted",
            "--wait",
            "--timeout",
            "10",
        ],
    );
    assert_eq!(admitted["outcome"], "replied");
    b.shutdown();
    let blocked = a.ok(json!({"op":"send","target":first,"body":"must not be delivered"}));
    let next = a.ok(json!({"op":"send","target":second,"body":"reply:after"}));
    a.shutdown();
    b.start();
    b.ok(json!({"op":"terminate","target":first}));
    a.start();
    let result = ctl(
        &a,
        &[
            "wait",
            "--message",
            next["message_id"].as_str().unwrap(),
            "--timeout",
            "10",
        ],
    );
    assert_eq!(result["result"]["output"]["text"], "reply:after");
    let proof = a.ok(json!({"op":"message_result","message_id":admitted["message_id"]}));
    assert_eq!(proof["delivery_state"], "completed", "{proof}");
    assert_eq!(proof["outcome"], "replied", "{proof}");
    assert_eq!(
        a.ok(json!({"op":"message_result","message_id":blocked["message_id"]}))["delivery_state"],
        "rejected"
    );
    assert_eq!(
        b.ok(json!({"op":"messages","target":first}))["messages"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

pub(super) fn projects(b: &Harness) {
    b.edit_config(|cfg|cfg["distributed"]=json!({
        "projects":{"api":{"cwd":b.tmp.path().canonicalize().unwrap(),"roles":["reviewer"],"sandbox":"read-only"}}
    }));
}
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise the ordered project lifecycle with the original approval and operation receipts"
)]
fn operator_project_worker_lifecycle_is_owner_bound_and_idempotent() {
    let (mut a, mut b, mut master) = network();
    projects(&b);
    a.start();
    b.start();
    master.start();
    let other = b.spawn("reply:other");
    b.settled(&other);
    see(&master, "beta", &other);
    master.ok(json!({"op":"read","target":other}));
    let request =
        json!({"op":"spawn","role":"reviewer","node":"beta","project":"api","body":"reply:from-b"});
    a.ok(json!({"op":"read","target":other}));
    master.expect_err(json!({"op":"spawn","role":"reviewer","node":"beta","project":"api","sandbox":"full-access","body":"bad"}),"invalid_value");
    let failed = support::command(cli_binary())
        .arg("--state-dir")
        .arg(&master.root)
        .args([
            "spawn",
            "reviewer",
            "--node",
            "beta",
            "--project",
            "wrong",
            "--body",
            "no",
        ])
        .output()
        .unwrap();
    assert_eq!(failed.status.code(), Some(2));
    assert_eq!(
        serde_json::from_slice::<Value>(&failed.stdout).unwrap()["error"]["field"],
        "--project"
    );
    let error = String::from_utf8(failed.stderr).unwrap();
    let key = error
        .split_once("--request-id ")
        .unwrap()
        .1
        .split_whitespace()
        .next()
        .unwrap();
    assert!(uuid::Uuid::parse_str(key).is_ok(), "{error}");
    let spawned = ctl(
        &master,
        &[
            "spawn",
            "reviewer",
            "--node",
            "beta",
            "--project",
            "api",
            "--body",
            "reply:from-b",
            "--request-id",
            "project-worker",
        ],
    );
    let agent = spawned["agent_id"].as_str().unwrap();
    assert!(spawned["operation_id"].as_str().unwrap().contains(".3.o."));
    assert!(agent.contains(".2.a."));
    assert_eq!(master.call_id("project-worker", request.clone()), spawned);
    b.settled(agent);
    let startup = master.ok(json!({"op":"message_result","message_id":spawned["message_id"]}));
    assert_eq!(startup["output"]["text"], "reply:from-b", "{startup}");
    // Simulate the origin dying after the owner committed but before
    // recording the reply. A moved alias cannot retarget this operation.
    master.shutdown();
    {
        let db = rusqlite::Connection::open(master.root.join("runtime/runtime.sqlite")).unwrap();
        db.execute(
            "UPDATE dh_operations SET response=NULL WHERE id=?1",
            [spawned["operation_id"].as_str().unwrap()],
        )
        .unwrap();
    }
    a.shutdown();
    b.shutdown();
    let home = a.tmp.path().canonicalize().unwrap();
    let ledger = home.join("authority");
    let roster = home.join("renamed.json");
    ctl(
        &a,
        &[
            "federation",
            "update",
            "--authority",
            ledger.to_str().unwrap(),
            "--slot",
            "2",
            "--alias",
            "renamed",
        ],
    );
    ctl(
        &a,
        &[
            "federation",
            "update",
            "--authority",
            ledger.to_str().unwrap(),
            "--slot",
            "1",
            "--alias",
            "beta",
        ],
    );
    ctl(
        &a,
        &[
            "federation",
            "roster",
            "--authority",
            ledger.to_str().unwrap(),
            "--out",
            roster.to_str().unwrap(),
        ],
    );
    for f in [&a, &b, &master] {
        ctl(
            f,
            &[
                "federation",
                "refresh",
                "--roster",
                roster.to_str().unwrap(),
            ],
        );
    }
    a.start();
    b.start();
    master.start();
    see(&master, "renamed", &other);
    assert_eq!(master.call_id("project-worker", request.clone()), spawned);
    assert!(
        master.call_id(
            "project-worker",
            json!({"op":"spawn","role":"reviewer","node":"alpha","project":"api","body":"other"})
        )["error"]
            .is_object()
    );
    // Restart leaves an idle conversation unloaded. Replaying its
    // receipt must neither start a new worker nor wake the original.
    assert_eq!(
        b.ok(json!({"op":"status","target":agent}))["agent"]["state"],
        "stopped"
    );
    assert_eq!(
        b.ok(json!({"op":"agents"}))["agents"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let status = ctl(&master, &["status", agent]);
    assert_eq!(status["agent"]["sandbox"], "read-only", "{status}");
    assert!(status["agent"].get("cwd").is_none());
    let page = ctl(&master, &["read", agent]);
    assert!(
        page["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["data"]["text"] == "reply:from-b"),
        "{page}"
    );
    assert!(!page.to_string().contains(b.tmp.path().to_str().unwrap()));
    let large = ctl(
        &master,
        &[
            "send",
            agent,
            "--mode",
            "redirect",
            "--body",
            "join-output:utf8",
            "--wait",
        ],
    );
    let overflow = large["result"]["output"]["artifact"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{large}"));
    let chunk = ctl(&master, &["output", overflow, "--limit", "128"]);
    assert!(
        chunk["text"]
            .as_str()
            .unwrap()
            .starts_with("{\"text\":\"🙂")
    );
    b.settled(agent);
    master.expect_err(json!({"op":"interrupt","target":agent}), "no_active_turn");
    let output = master.ok(json!({"op":"read","target":agent}));
    let artifact = output["events"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|e| e["data"]["artifact"]["id"].as_str())
        .unwrap();
    master.expect_err(
        json!({"op":"output","id":artifact,"offset":10}),
        "invalid_artifact_offset",
    );
    master.expect_err(
        json!({"op":"output","id":artifact,"offset":999_999_999}),
        "artifact_unavailable",
    );
    let data = ctl(&master, &["output", artifact, "--limit", "128"]);
    assert!(data["text"].as_str().unwrap().starts_with("{\"text\":\"🙂"));
    b.ok(json!({"op":"send","target":agent,"body":r#"ask:{"message":"Go?","request_id":"q"}"#}));
    let q = support::wait::wait_until(
        support::wait::TEST_TIMEOUT,
        support::wait::POLL_INTERVAL,
        "project approval",
        || {
            let page = master.ok(json!({"op":"approvals","agent":agent}));
            page["approvals"][0]["id"].as_str().map(str::to_owned)
        },
    );
    assert_eq!(
        master.ok(json!({"op":"approval","approval_id":q}))["approval"]["message"],
        "Go?"
    );
    support::wait::wait_until(
        support::wait::TEST_TIMEOUT,
        support::wait::POLL_INTERVAL,
        "remote attention in the operator tree",
        || {
            let tree = master.ok(json!({"op":"tree","all":true}));
            tree["agents"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| {
                    r["id"] == agent
                        && r["node"] == "renamed"
                        && r["online"] == true
                        && r["approval_id"] == q
                })
                .then_some(())
        },
    );
    let snapshot = master.ok(json!({"op":"attach","target":agent,"limit":5}));
    assert_eq!(snapshot["live"]["agent_id"], agent);
    assert_eq!(snapshot["agent"]["approval_id"], q);
    assert!(snapshot["agent"].get("cwd").is_none());
    let cursor = &snapshot["events"]["cursor"];
    assert!(cursor.is_number());
    let answer = master.ok(json!({"op":"respond","approval_id":q,"action":"accept"}));
    let refresh = master.ok(json!({"op":"attach","target":agent,"after":cursor}));
    assert!(refresh["agent"]["approval_id"].is_null());
    assert!(
        refresh["events"]["events"].as_array().unwrap().iter().all(
            |e| e["agent_id"] == agent && e["seq"].as_u64().unwrap() > cursor.as_u64().unwrap()
        )
    );
    assert_eq!(answer["recipient"], agent);
    master.expect_err(
        json!({"op":"respond","approval_id":q,"action":"decline"}),
        "approval_closed",
    );
    b.settled(agent);
    let msgs = b.ok(json!({"op":"messages","target":agent}));
    let row = &msgs["messages"][0];
    assert_eq!(row["kind"], "approval_answer", "{row}");
    assert!(row["sender"].as_str().unwrap().starts_with("operator:"));
    for op in ["stop", "resume", "terminate"] {
        master.ok(json!({"op":op,"target":agent}));
        if op == "stop" {
            b.wait(agent, |a| a.state == "stopped");
        }
        if op == "resume" {
            b.settled(agent);
        }
    }
    b.wait_purgeable(agent);
    b.ok(json!({"op":"purge","target":agent}));
    master.expect_err(
        json!({"op":"send","target":agent,"mode":"steer","body":"too late"}),
        "agent_purged",
    );
    master.expect_err(json!({"op":"approval","approval_id":q}), "invalid_request");
    master.expect_err(
        json!({"op":"respond","approval_id":q,"action":"accept"}),
        "invalid_request",
    );
    b.shutdown();
    master.shutdown();
    master.start();
    assert_eq!(master.call_id("project-worker", request), spawned);
}

#[test]
fn any_hosted_agent_can_launch_a_remote_worker_and_receive_a_reply() {
    let (mut a, mut b, _) = network();
    let lead = peer_agent(&mut a);
    projects(&b);
    a.start();
    b.start();
    see(&b, "alpha", &lead);
    let nodes = remote_tool(&a, &lead, "hive_nodes", json!({}));
    assert_eq!(
        nodes["nodes"][1]["projects"]["api"],
        json!({"roles":["reviewer"],"sandbox":"read-only"}),
        "{nodes}"
    );
    let spawn = remote_tool(
        &a,
        &lead,
        "hive_spawn",
        json!({"node":"beta","project":"api","role":"reviewer","body":"ping","request_id":"child"}),
    );
    let child = spawn["agent_id"].as_str().unwrap();
    received(&a, &lead, child, "pong");
    let live = remote_tool(&a, &lead, "hive_agents", json!({"node":"beta"}));
    assert_eq!(live["agents"][0]["id"], child, "{live}");
    assert_eq!(live["cached"], false);
    let status = b.ok(json!({"op":"status","target":child}));
    assert!(status["agent"]["parent_id"].is_null());
    assert_eq!(status["agent"]["lifetime"], "independent");
    assert_eq!(status["agent"]["sandbox"], "read-only");
    let terminated = remote_tool(
        &a,
        &lead,
        "hive_terminate",
        json!({"target":child,"request_id":"stop-child"}),
    );
    assert_eq!(terminated["agent_id"], child, "{terminated}");
    b.wait_purgeable(child);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "Follow one file through source loss, replay and quota exhaustion"
)]
fn snapshots_cross_nodes_and_replay_without_the_source() {
    let (mut a, mut b) = pair();
    let target = peer_agent(&mut b);
    let home = a.tmp.path().canonicalize().unwrap();
    let root = home.join("export");
    fs::create_dir(&root).unwrap();
    let file = root.join("evidence.txt");
    fs::write(&file, b"evidence at acceptance").unwrap();
    #[cfg(feature = "comb")]
    let credential = {
        let path = root.join("private/reviewer.json");
        fs::create_dir(path.parent().unwrap()).unwrap();
        fs::write(&path, b"fixture").unwrap();
        path
    };
    #[cfg(feature = "comb")]
    a.edit_config(|c| {
        c["roles"]["reviewer"]["comb"] = json!({"credential_file":credential});
    });
    a.start();
    b.start();
    see(&a, "beta", &target);
    let request = |p: &std::path::Path| json!({"op":"send","target":target,"body":"reply:confirmed","attachments":[p]});
    #[cfg(feature = "comb")]
    assert!(a.call(request(&credential))["error"].is_object());
    b.shutdown();
    let link = root.join("link");
    std::os::unix::fs::symlink(&file, &link).unwrap();
    let alias = root.join("alias");
    fs::hard_link(&file, &alias).unwrap();
    assert!(a.call(request(&alias))["error"].is_object());
    fs::remove_file(alias).unwrap();
    assert!(a.call(request(&link))["error"].is_object());
    let oversized = root.join("large");
    fs::write(&oversized, vec![0; 256 * 1024 + 1]).unwrap();
    assert!(a.call(request(&oversized))["error"].is_object());
    let secret = home.join(".hidden.txt");
    fs::write(&secret, b"private").unwrap();
    assert!(a.call(request(&secret))["error"].is_object());
    let receipt = a.call_id("file-once", request(&file));
    assert_eq!(receipt["delivery_state"], "queued_remote", "{receipt}");
    fs::write(&file, b"new contents").unwrap();
    let blocked = a.call_id("file-blocked", request(&file));
    let blocked = blocked["message_id"].as_str().unwrap();
    fs::remove_file(&file).unwrap();
    assert_eq!(a.call_id("file-once", request(&file)), receipt);
    a.shutdown();
    {
        let db = rusqlite::Connection::open(a.root.join("runtime/runtime.sqlite")).unwrap();
        assert_eq!(db.execute("DELETE FROM dh_parcels WHERE message=(SELECT message FROM dh_outbox ORDER BY seq DESC LIMIT 1)",[]).unwrap(),1);
    }
    b.start();
    a.start();
    see(&a, "beta", &target);
    let first = ctl(
        &a,
        &[
            "wait",
            "--message",
            receipt["message_id"].as_str().unwrap(),
            "--timeout",
            "10",
        ],
    );
    assert_eq!(first["outcome"], "replied", "{first}");
    support::wait::wait_until(
        support::wait::TEST_TIMEOUT,
        support::wait::POLL_INTERVAL,
        "automatic skip",
        || {
            (a.ok(json!({"op":"message_result","message_id":blocked}))["outcome"] == "cancelled")
                .then_some(())
        },
    );
    let mailbox = b.ok(json!({"op":"messages","target":target}));
    let row = mailbox["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == receipt["message_id"])
        .unwrap();
    let path = PathBuf::from(
        row["attachments"][0]["source"]["path"]
            .as_str()
            .unwrap_or_else(|| panic!("{row}")),
    );
    assert!(path.starts_with(b.root.canonicalize().unwrap()) || path.starts_with(&b.root));
    assert_eq!(fs::read(path).unwrap(), b"evidence at acceptance");
    b.shutdown();
    fs::write(&file, b"cancel before delivery").unwrap();
    let manual = a.ok(request(&file));
    a.shutdown();
    ctl(
        &a,
        &[
            "federation",
            "skip",
            "--message",
            manual["message_id"].as_str().unwrap(),
        ],
    );
    let quota = {
        let db = rusqlite::Connection::open(b.root.join("runtime/runtime.sqlite")).unwrap();
        assert_eq!(
            db.execute(
                "UPDATE dh_parcels SET charge=16777216 WHERE root IS NULL",
                []
            )
            .unwrap(),
            1
        );
        a.start();
        a.ok(request(&file))
    };
    b.start();
    see(&a, "beta", &target);
    let after = ctl(
        &a,
        &[
            "send",
            &target,
            "--body",
            "reply:next",
            "--wait",
            "--timeout",
            "10",
        ],
    );
    assert_eq!(after["outcome"], "replied");
    for rejected in [&manual, &quota] {
        let state = a.ok(json!({"op":"message_result","message_id":rejected["message_id"]}));
        assert_eq!(state["outcome"], "cancelled", "{state}");
    }
}

fn remote_receipts(a: &Harness, target: &str, message: &str) {
    assert_eq!(
        a.ok(json!({"op":"messages","target":target}))["messages"][0]["id"],
        message
    );
    let page = ctl(a, &["messages", target, "--limit", "20"]);
    assert_eq!(page["messages"][0]["id"], message);
    assert_eq!(
        a.ok(json!({"op":"messages","target":target,"before":null})),
        page
    );

    for (request, field) in [
        (
            json!({"op":"messages","target":target,"before":"bad"}),
            "/before",
        ),
        (
            json!({"op":"messages","target":target,"limit":201}),
            "/limit",
        ),
        (json!({"op":"agents","limit":201}), "/limit"),
        (json!({"op":"agents","after":1}), "/after"),
        (json!({"op":"agents","after":0,"node":"beta"}), "/after"),
        (json!({"op":"agents","node":"unknown"}), "/node"),
        (
            json!({"op":"send","target":target,"delay_second":4,"body":"typo"}),
            "/op",
        ),
        (
            json!({"op":"send","target":target,"delay_seconds":0,"body":"late"}),
            "/delay_seconds",
        ),
    ] {
        let value = a.call(request);
        assert_eq!(value["error"]["field"], field, "{value}");
    }
}

#[test]
fn malformed_federation_options_never_create_the_state_root() {
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let root = tmp.path().join("absent");
    let state = root.to_str().unwrap();
    for (args, field) in [
        (
            vec![
                "--state-dir",
                state,
                "federation",
                "join",
                "--identity",
                "absent",
                "--roster",
                "absent",
                "--authority-key",
                "PRIVATE",
            ],
            "--authority-key",
        ),
        (
            vec![
                "--state-dir",
                state,
                "federation",
                "skip",
                "--message",
                "PRIVATE",
            ],
            "--message",
        ),
        (
            vec![
                "federation",
                "admit",
                "--authority",
                state,
                "--alias",
                "node",
                "--address",
                "0.0.0.0:0",
                "--certificate",
                "PRIVATE",
            ],
            "--address",
        ),
        (
            vec![
                "federation",
                "update",
                "--authority",
                state,
                "--slot",
                "1",
                "--certificate",
                "PRIVATE",
            ],
            "--certificate",
        ),
    ] {
        let output = support::command(cli_binary()).args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["error"]["field"], field, "{value}");
        assert!(!String::from_utf8_lossy(&output.stdout).contains("PRIVATE"));
        assert!(!String::from_utf8_lossy(&output.stderr).contains("PRIVATE"));
        assert!(!root.exists());
    }
}

fn check_remote_status_input(f: &Harness, agent: &str) {
    for (target, flag, expected) in [
        (agent, vec!["--instructions"], "--instructions"),
        ("00000000-0000-4000-8000-000000000001", vec![], "TARGET"),
    ] {
        let response = support::command(cli_binary())
            .arg("--state-dir")
            .arg(&f.root)
            .args(["status", target])
            .args(flag)
            .output()
            .unwrap();
        let value: Value = serde_json::from_slice(&response.stdout).unwrap();
        assert_eq!(response.status.code(), Some(2), "{value}");
        assert_eq!(value["error"]["field"], expected, "{value}");
        assert!(!value.to_string().contains(target));
    }
}

#[test]
fn bare_authority_identity_and_roster_paths_use_the_calling_directory() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let home = temp.path();
    let exec = |args: &[&str]| {
        support::command(cli_binary())
            .current_dir(home)
            .arg("federation")
            .args(args)
            .output()
            .unwrap()
    };
    for name in ["keys", "public"] {
        let path = home.join(name);
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(
            &path,
            std::fs::Permissions::from_mode(if name == "keys" { 0o700 } else { 0o777 }),
        )
        .unwrap();
    }
    let run = |args: &[&str]| -> Value {
        let out = exec(args);
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    };
    run(&["init", "--authority", "membership"]);
    let key = run(&["keygen", "--identity", "keys"]);
    run(&[
        "admit",
        "--authority",
        "membership",
        "--alias",
        "peer",
        "--address",
        "127.0.0.1:8123",
        "--certificate",
        key["certificate"].as_str().unwrap(),
    ]);
    run(&[
        "update",
        "--authority",
        "membership",
        "--slot",
        "1",
        "--alias",
        "renamed",
    ]);
    run(&["retire", "--authority", "membership", "--slot", "1"]);
    run(&[
        "roster",
        "--authority",
        "membership",
        "--out",
        "signed.json",
    ]);
    for path in [
        "absent/sub/signed.json",
        "absent/",
        "absent/.",
        "signed.json",
        "signed.json/other",
        "public/signed.json",
    ] {
        let out = exec(&["roster", "--authority", "membership", "--out", path]);
        let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(out.status.code(), Some(2), "{reply}");
        assert_eq!(reply["error"]["field"], "--out");
    }
    assert!(!home.join("absent").exists());
}

#[test]
fn live_messages_and_startup_have_one_owner_receipt_and_snapshot() {
    let (mut a, mut b) = pair();
    projects(&b);
    a.start();
    b.start();
    let other = b.spawn("reply:ready");
    see(&a, "beta", &other);
    let file = a.tmp.path().canonicalize().unwrap().join("source.txt");
    let request = json!({"op":"spawn","node":"beta","project":"api","role":"reviewer","body":"hold","attachments":[file]});
    fs::write(&file, "startup").unwrap();
    let spawn = a.call_id("start-once", request.clone());
    let agent = spawn["agent_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{spawn}"));
    fs::remove_file(&file).unwrap();
    assert_eq!(spawn, a.call_id("start-once", request));
    b.wait(agent, |v| v.state == "running");
    let startup = &spawn["message_id"];
    let steer = a.ok(json!({"op":"send","target":agent,"mode":"steer","body":"continue"}));
    let wait = |message: &Value| {
        ctl(
            &a,
            &[
                "wait",
                "--message",
                message.as_str().unwrap(),
                "--timeout",
                "10",
            ],
        )
    };
    support::wait::wait_until(
        support::wait::TEST_TIMEOUT,
        support::wait::POLL_INTERVAL,
        "steer reaches the running turn",
        || {
            let delivery = a.ok(json!({"op":"message_result","message_id":steer["message_id"]}));
            (delivery["delivery_state"] == "submitted").then_some(())
        },
    );
    let request = json!({"op":"send","mode":"redirect","target":agent,"body":"reply:redirection","attachments":[file]});
    fs::write(&file, "redirect").unwrap();
    let redirect = a.call_id("redirect-once", request.clone());
    fs::remove_file(&file).unwrap();
    assert!(
        redirect["message_id"]
            .as_str()
            .is_some_and(|id| id.contains(".2.m.")),
        "{redirect}"
    );
    assert_eq!(a.call_id("redirect-once", request), redirect);
    let result = wait(&redirect["message_id"]);
    assert_eq!(result["outcome"], "replied", "{result}");
    assert_eq!(
        result["result"]["output"]["text"], "reply:redirection",
        "{result}"
    );
    let page = ctl(&a, &["messages", agent, "--limit", "2"]);
    assert_eq!(page["messages"][0]["id"], redirect["message_id"]);
    assert_eq!(page["messages"][1]["id"], steer["message_id"]);
    let earlier = a.ok(json!({"op":"messages","target":agent,"before":page["next_before"]}));
    assert_eq!(&earlier["messages"][0]["id"], startup);
    let first = a.ok(json!({"op":"message_result","message_id":startup}));
    assert_eq!(first["delivery_state"], "interrupted", "{first}");
    let rows = b.ok(json!({"op":"messages","target":agent}));
    for (id, text) in [(startup, "startup"), (&redirect["message_id"], "redirect")] {
        let row = rows["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| &r["id"] == id)
            .unwrap();
        let path = row["attachments"][0]["source"]["path"]
            .as_str()
            .unwrap_or_else(|| panic!("{row}"));
        assert_eq!(fs::read_to_string(path).unwrap(), text);
    }
    a.expect_err(
        json!({"op":"send","target":agent,"mode":"steer","body":"too late"}),
        "no_active_turn",
    );
}

#[test]
fn delayed_file_is_delivered_once_while_the_origin_sleeps() {
    let (mut a, mut b) = pair();
    let agent = peer_agent(&mut b);
    a.start();
    b.start();
    see(&a, "beta", &agent);
    let path = a.tmp.path().canonicalize().unwrap().join("proof.txt");
    fs::write(&path, "immutable").unwrap();
    let request = json!({"op":"send","target":agent,"body":"reply:late","delay_seconds":3,"attachments":[path]});
    let accepted = a.call_id("scheduled-once", request.clone());
    assert!(accepted["not_before"].is_number(), "{accepted}");
    fs::remove_file(&path).unwrap();
    let id = &accepted["message_id"];
    support::wait::wait_until(
        support::wait::TEST_TIMEOUT,
        support::wait::POLL_INTERVAL,
        "timer installed",
        || {
            let view = a.ok(json!({"op":"message_result","message_id":id}));
            (view["delivery_state"] == "scheduled").then_some(())
        },
    );
    a.shutdown();
    let rows = support::wait::wait_until(
        support::wait::TEST_TIMEOUT,
        support::wait::POLL_INTERVAL,
        "offline delivery",
        || {
            let view = b.ok(json!({"op":"messages","target":agent}));
            view["messages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == *id && r["state"] == "completed")
                .cloned()
        },
    );
    assert_eq!(rows["not_before"], accepted["not_before"]);
    assert_eq!(
        fs::read_to_string(rows["attachments"][0]["source"]["path"].as_str().unwrap()).unwrap(),
        "immutable"
    );
    let db = rusqlite::Connection::open(b.root.join("runtime/runtime.sqlite")).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM dh_parcels WHERE root IS NULL",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    a.start();
    assert_eq!(a.call_id("scheduled-once", request), accepted);
    see(&a, "beta", &agent);
    let result = ctl(
        &a,
        &["wait", "--message", id.as_str().unwrap(), "--timeout", "10"],
    );
    assert_eq!(result["outcome"], "replied", "{result}");
}

#[test]
fn hosted_redirect_outcome_precedes_lost_reply_and_is_acknowledged_once() {
    let (mut a, mut b) = pair();
    let sender = peer_agent(&mut a);
    let target = peer_agent(&mut b);
    a.start();
    b.start();
    see(&a, "beta", &target);
    let args =
        json!({"target":target,"mode":"redirect","body":"hold","request_id":"redirect-held"});
    let sent = remote_tool(&a, &sender, "hive_send", args.clone());
    b.wait(&target, |v| v.state == "running");
    a.settled(&sender);
    a.shutdown();
    let db =
        |f: &Harness| rusqlite::Connection::open(f.root.join("runtime/runtime.sqlite")).unwrap();
    // Roll back only the observer's decision copy. The durable token survives.
    assert_eq!(
        db(&a)
            .execute(
                "UPDATE dh_operations SET response=NULL,message=NULL,recipient=NULL WHERE id=?1",
                [sent["operation_id"].as_str().unwrap()]
            )
            .unwrap(),
        1
    );
    b.ok(json!({"op":"interrupt","target":target}));
    b.settled(&target);
    let queued = || {
        db(&b)
            .query_row(
                "SELECT count(*) FROM dh_outcomes WHERE operation=?1 AND state='interrupted'",
                [sent["operation_id"].as_str().unwrap()],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
    };
    assert_eq!(queued(), 1);
    a.start();
    see(&a, "beta", &target);
    let notice = format!(
        "Remote delivery of {} ended with interrupted.",
        sent["message_id"].as_str().unwrap()
    );
    received(&a, &sender, "hive", &notice);
    support::wait::wait_until(
        support::wait::TEST_TIMEOUT,
        support::wait::POLL_INTERVAL,
        "failure acknowledged",
        || (queued() == 0).then_some(()),
    );
    assert_eq!(
        db(&b)
            .query_row(
                "SELECT pending FROM dh_inbound WHERE operation=?1",
                [sent["operation_id"].as_str().unwrap()],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    assert_eq!(remote_tool(&a, &sender, "hive_send", args), sent);
    let history = remote_tool(&a, &sender, "hive_messages", json!({"target":target}));
    assert_eq!(
        history["messages"][0]["outcome"], "interrupted",
        "{history}"
    );
    let rows = a.ok(json!({"op":"messages","target":sender}));
    assert_eq!(
        rows["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["body"] == notice)
            .count(),
        1
    );
}
