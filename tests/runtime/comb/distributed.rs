//! Two real, separately owned knowledge roots and two daemon processes.
use super::super::distributed::{ctl, hosted, pair, remote_tool};
use super::*;

fn online(b: &Harness) {
    support::wait::wait_until(
        support::wait::TEST_TIMEOUT,
        support::wait::POLL_INTERVAL,
        "reconnected peer",
        || {
            let nodes = ctl(b, &["nodes"]);
            nodes["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["online"] == true)
                .then_some(())
        },
    );
}
fn page(service: &CombService) -> Value {
    service.request(Operation::Put(comb_protocol::service::api::PutRequest {
        slug: "components/writer".parse().unwrap(),
        markdown: "---\ntitle: Writer\n---\nInitial summary".into(),
        expected_hash: None,
        request_id: "init".parse().unwrap(),
        run: None,
    }))
}
fn mesh_principals(a: &Harness, remote: &CombService, id: &Value, source: &str) {
    let roleless=a.spawned(json!({"op":"spawn","cwd":a.tmp.path(),"auth":"main","model":"gpt-5.6-terra","body":"reply:ready"})).agent_id;
    a.settled(&roleless);
    let branch = a
        .spawned(json!({"op":"spawn","from_agent":source,"role":"ping","body":"reply:ready"}))
        .agent_id;
    a.settled(&branch);
    for (agent, slug, role) in [
        (&roleless, "concepts/roleless", Value::Null),
        (&branch, "concepts/branch", json!("implementor")),
    ] {
        let info = remote_tool(a, agent, "hive_combs", json!({}));
        assert_eq!(info["combs"][0]["role"], role);
        remote_tool(
            a,
            agent,
            "comb_put",
            json!({"comb_id":id,"slug":slug,"markdown":"---\ntitle: Claim\n---\nRecorded","request_id":"record"}),
        );
        let page = remote.get(slug);
        let author = &page["page"]["metadata"]["author"];
        assert_eq!(author["id"], agent.as_str());
        assert_eq!(author["role"], role);
        let read = remote_tool(a, agent, "comb_get", json!({"comb_id":id,"slug":slug}));
        assert_eq!(read["result"], page);
    }
}
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "The same request key traverses discovery, restoration, retries and local conflicts"
)]
fn remote_writes_have_stable_receipts_and_cannot_fall_back_to_local() {
    let (mut a, mut b) = pair();
    let local = CombService::new();
    let mut remote = CombService::new();
    let initial = page(&local);
    page(&remote);
    a.edit_config(|c| c["comb"] = json!({"credential_file":local.credential}));
    a.start();
    let agent = a.spawn("reply:ready");
    a.settled(&agent);
    assert_eq!(
        remote_tool(&a, &agent, "hive_combs", json!({}))["combs"],
        json!([])
    );
    let bridge = remote.remote_bridge();
    let root = remote.directory.path().canonicalize().unwrap();
    let enrollment = ctl(
        &b,
        &[
            "federation",
            "export-comb",
            "--name",
            "design",
            "--knowledge-root",
            root.to_str().unwrap(),
            "--credential-file",
            bridge.to_str().unwrap(),
        ],
    );
    let record = PathBuf::from(enrollment["registration"].as_str().unwrap());
    let id = &enrollment["comb_id"];
    remote.registered(&record);
    b.start();
    online(&a);
    let nodes = remote_tool(&a, &agent, "hive_nodes", json!({}));
    let store = &nodes["nodes"][1]["combs"][0];
    assert_eq!(store["name"], "design", "{nodes}");
    assert_eq!(store["id"], *id);
    let list = remote_tool(&a, &agent, "hive_combs", json!({}));
    assert_eq!(list["combs"][0]["comb_id"], *id);
    let slug = "components/writer";
    let get = json!({"comb_id":id,"slug":slug});
    let before = remote_tool(&a, &agent, "comb_get", get.clone());
    let mut append = json!({"comb_id":id,"slug":slug,"text":"Queue depth was eleven.","source":"commit:abc123",
        "expected_hash":before["result"]["hash"],"summary":"Eleven queued jobs.","request_id":"stable-1"});
    let first = remote_tool(&a, &agent, "comb_append", append.clone());
    assert_eq!(first["request_id"], "stable-1");
    let operation = first["operation_id"].as_str().unwrap();
    assert!(operation.contains(".1.o."));
    assert_eq!(
        remote.get(slug)["page"]["timeline"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    b.shutdown();
    // Simulate losing the owner-side result publication after Comb
    // committed. Recovery has only the reservation and the native receipt.
    {
        let db = rusqlite::Connection::open(b.root.join("runtime/runtime.sqlite")).unwrap();
        assert_eq!(db.execute("UPDATE dh_knowledge_writes SET decision=NULL,request='lost-result' WHERE operation=?1 AND decision IS NOT NULL",[operation]).unwrap(),1);
    }
    let offline = hosted(&a, &agent, "comb_append", append.clone(), false);
    assert_eq!(offline["error"]["operation_id"], operation);
    assert_eq!(offline["error"]["file_committed"], true);
    let late = "components/later";
    let missing = json!({"comb_id":id,"slug":late,"text":"Arrived","source":"commit:late","request_id":"later"});
    let never_sent = hosted(&a, &agent, "comb_append", missing.clone(), false);
    assert_eq!(never_sent["error"]["file_committed"], false, "{never_sent}");
    assert_eq!(never_sent["error"]["code"], "comb_unavailable");
    b.start();
    online(&a);
    let retry = remote_tool(&a, &agent, "comb_append", append.clone());
    assert_eq!(retry["operation_id"], operation);
    assert_eq!(retry["replayed"], true);
    assert_eq!(local.get(slug)["hash"], initial["hash"]);
    let doc = remote_tool(&a, &agent, "comb_get", get);
    assert_eq!(doc["result"], remote.get(slug));
    assert_eq!(doc["authors"][agent.as_str()], agent);
    assert_eq!(doc["node_slot"], 2);
    let found = remote_tool(
        &a,
        &agent,
        "comb_search",
        json!({"comb_id":id,"query":"eleven","mode":"text"}),
    );
    assert_eq!(found["comb_id"], *id);
    assert_eq!(found["result"]["results"][0]["slug"], slug, "{found}");
    let no = |args| hosted(&a, &agent, "comb_append", args, false)["error"]["code"].clone();
    let mut local_retry = append.clone();
    local_retry.as_object_mut().unwrap().remove("comb_id");
    assert_eq!(no(local_retry), "binding_conflict");
    append["text"] = json!("Changed under old key.");
    assert_eq!(no(append.clone()), "binding_conflict");
    append["request_id"] = json!("stale-2");
    assert_eq!(no(append.clone()), "conflict");
    append.as_object_mut().unwrap().remove("request_id");
    assert_eq!(no(append), "missing_request_id");
    assert_eq!(
        remote.get(slug)["page"]["timeline"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let duplicate = hosted(
        &a,
        &agent,
        "comb_put",
        json!({"comb_id":id,"slug":slug,"markdown":"---\ntitle: Unsafe\n---\nReplace", "request_id":"duplicate"}),
        false,
    );
    assert_eq!(duplicate["error"]["code"], "conflict", "{duplicate}");
    let changed = remote_tool(
        &a,
        &agent,
        "comb_append",
        json!({"comb_id":id,"slug":slug,"text":"One more observation.","source":"commit:second","request_id":"another-key"}),
    );
    assert_ne!(changed["operation_id"], operation);

    // A page absent at admission need not stay absent. A confirmed miss
    // can be retried with exactly the original input and operation.
    let miss = hosted(&a, &agent, "comb_append", missing.clone(), false);
    assert_eq!(miss["error"]["code"], "not_found", "{miss}");
    assert_eq!(
        miss["error"]["operation_id"],
        never_sent["error"]["operation_id"]
    );
    assert_eq!(miss["error"]["file_committed"], false);
    let invalid = hosted(
        &a,
        &agent,
        "comb_append",
        json!({"comb_id":id,"slug":slug,"summary":"No hash.","source":"commit:bad","text":"Bad summary.","request_id":"missing-hash"}),
        false,
    );
    let error = &invalid["error"];
    assert_eq!(error["code"], "missing_argument", "{invalid}");
    assert_eq!(error["field"], "/arguments/expected_hash");
    assert_eq!(error["request_id"], "missing-hash");
    assert!(error["operation_id"].is_string());
    assert_eq!(error["file_committed"], false);
    remote_tool(
        &a,
        &agent,
        "comb_put",
        json!({"comb_id":id,"slug":late,"markdown":"---\ntitle: Later\n---\nCreated", "request_id":"new"}),
    );
    let now = remote_tool(&a, &agent, "comb_append", missing);
    assert_eq!(now["operation_id"], miss["error"]["operation_id"]);
    let graph = hosted(
        &a,
        &agent,
        "comb_search",
        json!({"comb_id":"*","query":"later","graph":{}}),
        false,
    );
    assert_eq!(graph["error"]["code"], "invalid_request");
    let plain = remote_tool(
        &a,
        &agent,
        "comb_search",
        json!({"comb_id":"*","query":"later","mode":"text"}),
    );
    let nullable = remote_tool(
        &a,
        &agent,
        "comb_search",
        json!({"comb_id":"*","query":"later","mode":"text","graph":null}),
    );
    assert_eq!(plain, nullable);

    // Definite local refusals allow corrected input, never a new destination.
    let mut change = json!({"slug":slug,"text":"Local.","source":"commit:local","summary":"Local summary.","expected_hash":doc["result"]["hash"],"request_id":"local-correction"});
    for _ in 0..2 {
        assert_eq!(no(change.clone()), "conflict");
    }
    change["comb_id"] = id.clone();
    assert_eq!(no(change.clone()), "binding_conflict");
    change.as_object_mut().unwrap().remove("comb_id");
    change["expected_hash"] = initial["hash"].clone();
    remote_tool(&a, &agent, "comb_append", change);

    // A second agent without a local credential gets its own namespace.
    a.shutdown();
    a.edit_config(|c| {
        c.as_object_mut().unwrap().remove("comb");
    });
    a.start();
    online(&a);
    let other = a.spawn("reply:ready");
    a.settled(&other);
    mesh_principals(&a, &remote, id, &other);
    let access = remote_tool(&a, &other, "hive_combs", json!({}));
    assert_eq!(access["combs"][0]["comb_id"], *id);
    let second = remote_tool(
        &a,
        &other,
        "comb_append",
        json!({"comb_id":id,"slug":slug,"text":"One more observation.","source":"commit:second","request_id":"another-key"}),
    );
    assert_ne!(second["operation_id"], changed["operation_id"]);
    assert_eq!(
        remote.get(slug)["page"]["timeline"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    // A restored/copy directory cannot inherit the proof even if every
    // credential field is the same. Keep the service rooted in the original.
    let mut record_data = comb_protocol::service::export::Binding::read(&record).unwrap();
    assert!(record_data.connection().is_ok());
    assert!(record_data.check_peer(&record, std::process::id()).is_ok());
    assert!(record_data.check_peer(&record, 0).is_err());
    let clone = tempfile::tempdir().unwrap();
    record_data.root = clone.path().canonicalize().unwrap();
    assert!(record_data.connection().is_err());
    let child = remote_tool(
        &a,
        &other,
        "hive_spawn",
        json!({"role":"implementor","body":"reply:child","request_id":"delegation"}),
    );
    let child = child["agent_id"].as_str().unwrap();
    a.settled(child);
    assert_eq!(
        remote_tool(&a, child, "hive_combs", json!({}))["combs"][0]["comb_id"],
        *id
    );
    // Same address, identical root and credentials, different process.
    // Require EOF on the actual socket before even one credential byte.
    remote.stop();
    let mut listener = replacement(&root);
    let refused = hosted(
        &a,
        &other,
        "comb_get",
        json!({"comb_id":id,"slug":slug}),
        false,
    );
    assert_eq!(refused["error"]["code"], "comb_unavailable", "{refused}");
    assert!(listener.wait().unwrap().success());

    a.shutdown();
    b.shutdown();
    ctl(
        &b,
        &[
            "federation",
            "retire-comb",
            "--comb-id",
            id.as_str().unwrap(),
        ],
    );
    b.start();
    a.start();
    online(&a);
    assert_eq!(
        remote_tool(&a, &other, "hive_combs", json!({}))["combs"],
        json!([])
    );
    let revoked = hosted(
        &a,
        &other,
        "comb_append",
        json!({"comb_id":id,"slug":slug,"text":"One more observation.","source":"commit:second","request_id":"another-key"}),
        false,
    );
    assert_eq!(revoked["error"]["file_committed"], true, "{revoked}");
    assert_eq!(revoked["error"]["operation_id"], second["operation_id"]);
}

#[test]
fn replacement_socket() {
    use std::{io::Read, os::unix::net::UnixListener};
    let Some(path) = std::env::var_os("HIVE_TEST_COMB_SOCKET") else {
        return;
    };
    let socket = PathBuf::from(path);
    let listener = UnixListener::bind(&socket).unwrap();
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
    listener.set_nonblocking(true).unwrap();
    fs::write(socket.with_file_name("ready"), b"").unwrap();
    let mut stream = support::wait::wait_until(
        support::wait::TEST_TIMEOUT,
        support::wait::POLL_INTERVAL,
        "connection to substituted service",
        || match listener.accept() {
            Ok((stream, _)) => Some(stream),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => None,
            Err(e) => panic!("{e}"),
        },
    );
    stream.set_nonblocking(true).unwrap();
    let count = support::wait::wait_until(
        Duration::from_secs(3),
        support::wait::POLL_INTERVAL,
        "EOF before credentials",
        || match stream.read(&mut [0u8; 1]) {
            Ok(n) => Some(n),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => None,
            Err(e) => panic!("{e}"),
        },
    );
    assert_eq!(count, 0);
}

fn export_store(node: &Harness, service: &mut CombService) -> Value {
    let bridge = service.remote_bridge();
    let root = service.directory.path().canonicalize().unwrap();
    let enrolled = ctl(
        node,
        &[
            "federation",
            "export-comb",
            "--name",
            "notes",
            "--knowledge-root",
            root.to_str().unwrap(),
            "--credential-file",
            bridge.to_str().unwrap(),
        ],
    );
    service.registered(std::path::Path::new(
        enrolled["registration"].as_str().unwrap(),
    ));
    enrolled["comb_id"].clone()
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "Prove graph evidence parity and scoped discovery before and after the same shutdown"
)]
fn native_graph_evidence_and_discovery_survive_export_and_disconnection() {
    let (mut a, mut b) = pair();
    let mut local = CombService::new();
    let mut remote = CombService::new();
    page(&local);
    page(&remote);
    let here = export_store(&a, &mut local);
    let there = export_store(&b, &mut remote);
    a.edit_config(|c| c["comb"] = json!({"credential_file":local.credential}));
    b.edit_config(|c| c["comb"] = json!({"credential_file":remote.credential}));
    a.start();
    b.start();
    online(&a);
    let agent = a.spawn("reply:ready");
    let author = b.spawn("reply:ready");
    a.settled(&agent);
    b.settled(&author);
    let anchor = "concepts/graph-a";
    let target = "components/writer";
    remote_tool(
        &b,
        &author,
        "comb_put",
        json!({"slug":anchor,"markdown":"---\ntitle: Choice\n---\n## Relations\n- [[depends_on::concepts/bridge]] [evidence:missing]","request_id":"source"}),
    );
    remote_tool(
        &b,
        &author,
        "comb_put",
        json!({"slug":"concepts/bridge","markdown":"---\ntitle: Bridge\n---\n## Relations\n- [[depends_on::components/writer]]","request_id":"bridge"}),
    );
    let graph = json!({"anchor":anchor,"to":target,"depth":2,"predicates":["depends_on"]});
    let check = |name: &str, mut args: Value| {
        let op = comb_protocol::service::mcp::operation(name, args.clone(), None).unwrap();
        let native = remote.request(op);
        args["comb_id"] = there.clone();
        let reply = remote_tool(&a, &agent, name, args);
        assert_eq!(reply["result"], native, "{name}");
        assert_eq!(reply["comb_id"], there);
        reply
    };
    let doc = check("comb_get", json!({"slug":anchor}));
    let key = doc["result"]["page"]["metadata"]["author"]["id"]
        .as_str()
        .unwrap();
    assert_eq!(doc["authors"][key], author);
    check("comb_graph", json!({"slug":anchor,"depth":2}));
    check("comb_list", json!({"limit":1}));
    check("comb_links", json!({"slug":anchor,"limit":1}));
    check("comb_backlinks", json!({"slug":target}));
    let report = check("comb_graph_query", graph.clone());
    assert_eq!(
        report["result"]["connection"]["edges"][0]["unresolved_references"],
        json!(["missing"])
    );
    let scoped = check(
        "comb_search",
        json!({"query":"absentneedle","mode":"text","limit":1,"graph":graph}),
    );
    let hits = &scoped["result"]["results"];
    assert_eq!(hits.as_array().unwrap().len(), 1);
    assert_eq!(hits[0]["matched_by"], "graph");
    let path = &scoped["result"]["graph"]["connection"];
    assert_eq!(path, &report["result"]["connection"]);
    assert_eq!(path["nodes"], json!([anchor, "concepts/bridge", target]));
    assert!(
        path["nodes"].as_array().unwrap()[1..]
            .iter()
            .any(|slug| slug != &hits[0]["slug"])
    );
    remote_tool(
        &b,
        &author,
        "comb_put",
        json!({"slug":"concepts/bad","markdown":"---\ntitle: Incomplete\n---\n## Relations\n- [[depends_on::Wrong]]","request_id":"incomplete"}),
    );
    let mut strict = graph;
    strict["strict"] = json!(true);
    strict["comb_id"] = there.clone();
    let failure = hosted(&a, &agent, "comb_graph_query", strict, false);
    assert_eq!(failure["error"]["code"], "graph_incomplete", "{failure}");

    let discover = || {
        remote_tool(
            &a,
            &agent,
            "comb_search",
            json!({"comb_id":"*","query":"summary","mode":"text"}),
        )
    };
    let all = discover();
    assert_eq!(all["complete"], true, "{all}");
    assert_eq!(all["groups"].as_array().unwrap().len(), 2);
    for (i, id) in [&here, &there].into_iter().enumerate() {
        let group = &all["groups"][i];
        assert_eq!(group["comb_id"], *id);
        assert_eq!(group["result"]["results"][0]["slug"], target);
    }
    b.shutdown();
    let partial = discover();
    assert_eq!(partial["complete"], false);
    assert_eq!(partial["groups"][0]["comb_id"], here);
    assert_eq!(partial["groups"][0]["local"], true);
    assert_eq!(partial["groups"][0]["result"]["results"][0]["slug"], target);
    assert_eq!(partial["groups"][1]["comb_id"], there);
    assert_eq!(partial["groups"][1]["error"]["code"], "comb_unavailable");
}

fn replacement(root: &std::path::Path) -> support::ChildGuard {
    let socket = root.join("comb.sock");
    let ready = root.join("ready");
    let listener = support::ChildGuard::new(
        support::command(std::env::current_exe().unwrap())
            .args(["--exact", "comb::distributed::replacement_socket"])
            .env("HIVE_TEST_COMB_SOCKET", &socket)
            .spawn()
            .unwrap(),
    );
    support::wait::wait_until(
        support::wait::TEST_TIMEOUT,
        support::wait::POLL_INTERVAL,
        "listening replacement",
        || ready.exists().then_some(()),
    );
    listener
}
#[test]
fn search_all_checks_the_owner_even_for_the_bound_local_export() {
    let (mut a, _) = pair();
    let mut service = CombService::new();
    let id = export_store(&a, &mut service);
    a.edit_config(|c| c["comb"] = json!({"credential_file":service.credential}));
    a.start();
    let agent = a.spawn("reply:ready");
    a.settled(&agent);
    service.stop();
    let mut listener = replacement(service.directory.path());
    let result = remote_tool(
        &a,
        &agent,
        "comb_search",
        json!({"comb_id":"*","query":"evidence","mode":"text"}),
    );
    assert_eq!(result["groups"].as_array().unwrap().len(), 1);
    assert_eq!(result["groups"][0]["comb_id"], id);
    assert_eq!(result["groups"][0]["error"]["code"], "comb_unavailable");
    assert!(listener.wait().unwrap().success());
}

mod editing;
