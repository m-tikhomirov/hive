//! Opt-in acceptance using independent daemons, roots, mock providers and certificates.
//! Run on a single Linux host. A loopback test does not measure WAN latency.
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    thread,
};

const WORKERS: usize = 10;
const MASTER: usize = WORKERS + 1;
const DEADLINE: Duration = Duration::from_secs(90);
fn alias(i: usize) -> String {
    format!("worker-{i}")
}
fn db(f: &Harness) -> rusqlite::Connection {
    let db = rusqlite::Connection::open_with_flags(
        f.root.join("runtime/runtime.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    db.busy_timeout(Duration::from_secs(3)).unwrap();
    db
}
fn configure(nodes: &mut [Harness]) -> Vec<String> {
    let names: Vec<_> = (0..WORKERS)
        .map(alias)
        .chain(std::iter::once("master".into()))
        .collect();
    let roster: Vec<_> = nodes
        .iter()
        .zip(&names)
        .map(|(node, name)| (node, name.as_str()))
        .collect();
    enroll(&roster);
    let mut ids = Vec::new();
    for f in nodes.iter_mut().take(WORKERS) {
        f.start();
        let id=f.ok(json!({"op":"spawn","role":"implementor","cwd":f.tmp.path().canonicalize().unwrap(),"body":"reply:ready"}))["agent_id"].as_str().unwrap().to_owned();
        f.settled(&id);
        f.shutdown();
        ids.push(id);
    }
    for (i, node) in nodes.iter().enumerate() {
        let root = node.tmp.path().canonicalize().unwrap().join("share");
        fs::create_dir(&root).unwrap();
        fs::write(
            root.join("sample.txt"),
            format!("proof from slot {}", i + 1),
        )
        .unwrap();
    }
    ids
}
fn connected(nodes: &[Harness]) {
    for (i, f) in nodes.iter().enumerate() {
        support::wait::wait_until(DEADLINE, Duration::from_millis(200), "full mesh", || {
            let page = f.ok(json!({"op":"agents","limit":50}));
            let count = page["agents"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|v| v["remote"] == true && v["online"] == true)
                .count();
            (count == WORKERS - usize::from(i < WORKERS)).then_some(())
        });
    }
}
fn local(f: &Harness, id: &str) -> Duration {
    let start = Instant::now();
    for _ in 0..10 {
        let reply = ctl(
            f,
            &[
                "send",
                id,
                "--body",
                "reply:ok",
                "--wait",
                "--timeout",
                "30",
            ],
        );
        assert_eq!(reply["outcome"], "replied");
    }
    start.elapsed()
}

struct Receipt {
    message: String,
    target: usize,
    body: String,
    latency: Duration,
}
fn send(f: &Harness, ids: &[String], origin: usize, target: usize, attach: bool) -> Receipt {
    let body = format!("reply:exchange-{origin}-{target}-{attach}");
    let mut args = json!({"target":ids[target],"body":body,"request_id":format!("mesh-{origin}-{target}-{attach}")});
    if attach {
        args["attachments"] = json!([f
            .tmp
            .path()
            .canonicalize()
            .unwrap()
            .join("share/sample.txt")]);
    }
    let start = Instant::now();
    let msg = if origin == WORKERS {
        let key = args.as_object_mut().unwrap().remove("request_id").unwrap();
        args["op"] = json!("send");
        // Ten simultaneous file requests can fill the bounded capture pool.
        // Only explicit backpressure permits retry, always under the same key.
        let sent = support::wait::wait_until(
            DEADLINE,
            support::wait::POLL_INTERVAL,
            "attachment admission",
            || {
                let result = f.call_id(key.as_str().unwrap(), args.clone());
                (result["error"]["code"] != "daemon_busy").then_some(result)
            },
        );
        assert_eq!(sent, f.call_id(key.as_str().unwrap(), args));
        sent
    } else {
        remote_tool(f, &ids[origin], "hive_send", args)
    };
    let message = msg["message_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{msg}"))
        .to_owned();
    Receipt {
        message,
        target,
        body,
        latency: start.elapsed(),
    }
}

fn check(nodes: &[Harness], ids: &[String], receipts: &[Receipt], attach: bool) {
    let mut unique = BTreeSet::new();
    for r in receipts {
        assert!(unique.insert(&r.message));
        let f = &nodes[r.target];
        let expected = received_by_id(f, &ids[r.target], &r.message);
        assert_eq!(expected["body"], r.body);
        if attach {
            let path = expected["attachments"][0]["source"]["path"]
                .as_str()
                .unwrap();
            let slot = r.message.split('.').nth(2).unwrap();
            assert_eq!(
                fs::read_to_string(path).unwrap(),
                format!("proof from slot {slot}")
            );
        }
    }
    assert_eq!(unique.len(), 100);
    let rounds = if attach { 2 } else { 1 };
    for f in &nodes[..WORKERS] {
        let db = db(f);
        support::wait::wait_until(
            DEADLINE,
            Duration::from_millis(100),
            "settled routes and turns",
            || {
                let (rows,complete,turns,settled):(i32,i32,i32,i32)=db.query_row("SELECT count(*),sum(m.state='completed'),count(DISTINCT d.recipient_turn),(SELECT count(*) FROM dh_outbox WHERE state='accepted') FROM dh_inbound i JOIN messages m ON m.id=i.message JOIN deliveries d ON d.message_id=m.id",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
                assert!(rows <= 10 * rounds);
                (rows == 10 * rounds && complete == rows && turns == rows && settled == 9 * rounds)
                    .then_some(())
            },
        );
    }
}
fn received_by_id(f: &Harness, agent: &str, id: &str) -> Value {
    support::wait::wait_until(DEADLINE, Duration::from_millis(150), "delivery", || {
        let rows = f.ok(json!({"op":"messages","target":agent,"limit":100}));
        rows["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .cloned()
    })
}
fn rss(nodes: &[Harness]) -> u64 {
    let pids = nodes
        .iter()
        .map(|f| f.daemon.as_ref().unwrap().id().to_string())
        .collect::<Vec<_>>()
        .join(",");
    let output = support::command("ps")
        .args(["-o", "rss=", "-p", &pids])
        .output()
        .unwrap();
    assert!(output.status.success());
    let values: Vec<u64> = std::str::from_utf8(&output.stdout)
        .unwrap()
        .split_whitespace()
        .map(|v| v.parse().unwrap())
        .collect();
    assert_eq!(values.len(), nodes.len());
    values.iter().sum()
}

#[test]
#[ignore = "eleven-daemon release acceptance"]
#[expect(
    clippy::too_many_lines,
    reason = "Keep the timed stages and recovery assertions in order across both rounds"
)]
fn ten_workers_and_operator_exchange_all_routes() {
    let baseline = {
        let mut f = Harness::new();
        f.start();
        let id = f.spawn("reply:ready");
        f.settled(&id);
        local(&f, &id)
    };
    let mut nodes: Vec<_> = (0..MASTER).map(|_| Harness::new()).collect();
    let ids = configure(&mut nodes);
    assert_eq!(ids.iter().collect::<BTreeSet<_>>().len(), WORKERS);
    for f in &mut nodes {
        f.start();
    }
    connected(&nodes);
    let enrolled = local(&nodes[0], &ids[0]);
    eprintln!("local_10_standalone={baseline:?} local_10_enrolled={enrolled:?}");
    for attach in [false, true] {
        let start = Instant::now();
        nodes[WORKERS].shutdown();
        nodes[0].shutdown();
        let mut receipts = thread::scope(|s| {
            let mut handles = Vec::new();
            for (origin, f) in nodes.iter().enumerate().take(WORKERS).skip(1) {
                let ids = &ids;
                handles.push(s.spawn(move || {
                    (0..WORKERS)
                        .filter(|j| *j != origin)
                        .map(|target| send(f, ids, origin, target, attach))
                        .collect::<Vec<_>>()
                }));
            }
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap())
                .collect::<Vec<_>>()
        });
        let backlog: i64 = nodes[1..WORKERS]
            .iter()
            .map(|f| {
                db(f)
                    .query_row(
                        "SELECT count(*) FROM dh_outbox WHERE state='queued_remote' AND peer=1",
                        [],
                        |r| r.get::<_, i64>(0),
                    )
                    .unwrap()
            })
            .sum();
        assert_eq!(backlog, 9);
        nodes[1].shutdown();
        nodes[1].start();
        let heal = Instant::now();
        nodes[0].start();
        nodes[WORKERS].start();
        connected(&nodes);
        for r in receipts.iter().filter(|r| r.target == 0) {
            received_by_id(&nodes[0], &ids[0], &r.message);
        }
        let catch_up = heal.elapsed();
        for target in 1..WORKERS {
            receipts.push(send(&nodes[0], &ids, 0, target, attach));
        }
        let master = &nodes[WORKERS];
        let replies = thread::scope(|s| {
            let requests: Vec<_> = (0..WORKERS)
                .map(|target| {
                    let ids = &ids;
                    s.spawn(move || {
                        let start = Instant::now();
                        let r = send(master, ids, WORKERS, target, attach);
                        let reply = ctl(
                            master,
                            &["wait", "--message", &r.message, "--timeout", "60"],
                        );
                        assert_eq!(reply["outcome"], "replied", "{reply}");
                        assert_eq!(reply["result"]["message_id"], r.message);
                        (r, start.elapsed())
                    })
                })
                .collect();
            requests
                .into_iter()
                .map(|t| t.join().unwrap())
                .collect::<Vec<_>>()
        });
        let mut latency = Vec::new();
        for (r, time) in replies {
            receipts.push(r);
            latency.push(time);
        }
        latency.sort_unstable();
        check(&nodes, &ids, &receipts, attach);
        let mut admissions: Vec<_> = receipts.iter().map(|r| r.latency).collect();
        admissions.sort_unstable();
        let mut usage = BTreeMap::new();
        for (i, f) in nodes.iter().enumerate() {
            let total: i64 = db(f)
                .query_row("SELECT coalesce(sum(charge),0) FROM dh_parcels", [], |r| {
                    r.get(0)
                })
                .unwrap();
            usage.insert(i, total);
        }
        eprintln!(
            "attachment={attach} routes=110 elapsed={:?} admission_p50={:?} admission_max={:?} reply_p50={:?} reply_max={:?} isolated_backlog={backlog} catch_up={catch_up:?} retained_charge={} daemon_rss_kib={}",
            start.elapsed(),
            admissions[49],
            admissions[99],
            latency[4],
            latency[9],
            usage.values().sum::<i64>(),
            rss(&nodes)
        );
    }
}

fn review_batch(nodes: &[Harness]) -> Value {
    let operations=(0..WORKERS).map(|i|{
        let mut item=json!({"op":"spawn","role":"reviewer","one_shot":true,"request_id":format!("review-{i}"),
            "body":match i {
                1=>r#"ask:{"message":"Approve","request_id":"question"}"#.into(),
                2=>"hold".into(),
                3=>"join-output:overflow".into(),
                _=>format!("reply:review-{i}"),
            }});
        if i==0{
            item["cwd"]=json!(nodes[0].tmp.path().canonicalize().unwrap());
        }else{
            item["node"]=json!(alias(i));
            item["project"]=json!("api");
        }
        item
    }).collect::<Vec<_>>();
    json!({"operations":operations,"per_operation":true,"join":{},"request_id":"ten-reviews"})
}

#[test]
#[ignore = "eleven-daemon release acceptance"]
fn ten_way_review_survives_sleep_purge_and_retirement() {
    let mut nodes: Vec<_> = (0..MASTER).map(|_| Harness::new()).collect();
    let agents = configure(&mut nodes);
    let lead = &agents[0];
    for node in &mut nodes[..WORKERS] {
        projects(node);
        node.start();
    }
    // The operator stays asleep for the entire delegation. One owner
    // goes away before dispatch, another is permanently retired later.
    nodes[9].shutdown();
    for (i, id) in agents.iter().enumerate().take(9).skip(1) {
        see(&nodes[0], &alias(i), id);
    }
    let args = review_batch(&nodes);
    let reply = remote_tool(&nodes[0], lead, "hive_batch", args.clone());
    let results = reply["results"].as_array().unwrap();
    assert_eq!(results.len(), WORKERS);
    assert_eq!(results[9]["error"]["code"], "not_started", "{reply}");
    let worker = results[1]["agent_id"].as_str().unwrap();
    let approval = nodes[1]
        .wait(worker, |s| s.waiting_on.as_deref() == Some("human"))
        .approval_id;
    nodes[0].shutdown();
    nodes[1].ok(json!({"op":"respond","approval_id":approval,"action":"accept"}));
    nodes[1].wait(worker, |s| s.task_outcome == "completed");
    nodes[1].wait_purgeable(worker);
    nodes[1].ok(json!({"op":"purge","target":worker}));
    nodes[2].shutdown();
    retire_third_member(&nodes[0]);
    nodes[0].start();
    let join = reply["join"]["join_id"].as_str().unwrap();
    let done = ctl(&nodes[0], &["wait", "--join", join, "--timeout", "60"]);
    let members = done["members"].as_array().unwrap();
    assert_eq!(members.len(), WORKERS);
    for (i, member) in members.iter().enumerate() {
        assert_eq!(member["position"], i);
        assert_eq!(
            member["outcome"],
            match i {
                2 => "uncertain",
                9 => "undeliverable",
                _ => "completed",
            }
        );
    }
    assert!(
        members[3]["output"]["read_target"]
            .as_str()
            .unwrap()
            .contains(".1.f.")
    );
    nodes[9].start();
    assert_eq!(remote_tool(&nodes[0], lead, "hive_batch", args), reply);
    let wakes: i64 = db(&nodes[0])
        .query_row(
            "SELECT count(*) FROM messages WHERE kind='join_result'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(wakes, 1);
}

fn retire_third_member(lead: &Harness) {
    let home = lead.tmp.path().canonicalize().unwrap();
    let authority = home.join("authority");
    let roster = home.join("retirement.json");
    ctl(
        lead,
        &[
            "federation",
            "retire",
            "--authority",
            authority.to_str().unwrap(),
            "--slot",
            "3",
        ],
    );
    ctl(
        lead,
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
        lead,
        &[
            "federation",
            "refresh",
            "--roster",
            roster.to_str().unwrap(),
        ],
    );
}
