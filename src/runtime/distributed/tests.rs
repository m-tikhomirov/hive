use super::*;

const NETWORK: &str = "11112222333344445555666677778888";
const LOCAL: &str = "abcdefab-abcd-4def-8def-abcdefabcdef";
fn db() -> (tempfile::TempDir, Connection) {
    let tmp = crate::runtime::test_directory();
    let db = crate::runtime::open_for_enrollment(&tmp.path().join("runtime.sqlite")).unwrap();
    db.execute(
        "INSERT INTO dh_node VALUES(1,?1,2,'anchor','key',0,1,NULL,0,1000)",
        [NETWORK],
    )
    .unwrap();
    db.execute("INSERT INTO dh_peers(slot,alias,operator,revision,seen,connected) VALUES(1,'first',0,1,?1,1),(2,'here',0,1,NULL,0),(3,'last',0,1,?1,0)",[i64::try_from(crate::state::now()).unwrap()]).unwrap();
    db.execute("INSERT INTO agents(id,data,process_options,auth_checked_revision,task_outcome,expired,auth,state)
            VALUES(?1,json_object('tool_catalog',3,'name','duplicate','role','reviewer'),'{}',0,'open',0,'demo','idle')",[LOCAL]).unwrap();
    db.execute("INSERT INTO dh_directory(owner,serial,name,role,state) VALUES(1,1,'duplicate','reviewer','idle'),(3,1,'duplicate','reviewer','stopped')",[]).unwrap();
    (tmp, db)
}

#[test]
fn live_listing_pages_beyond_the_snapshot_without_duplicates() {
    let (_tmp, db) = db();
    db.execute("UPDATE dh_node SET ceiling=4096", []).unwrap();
    db.execute("WITH RECURSIVE nums(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM nums WHERE i<1150)
        INSERT INTO agents(id,data,process_options,auth_checked_revision,task_outcome,expired,auth,state)
        SELECT printf('worker-%d',i),json_object('tool_catalog',3,'role','worker'),'{}',0,'open',0,'demo','idle' FROM nums",[]).unwrap();
    let scope = Scope::read(&db).unwrap();
    let mut after = 0;
    let mut total = 0;
    loop {
        let page = scope
            .owner_listing(1, NETWORK.into(), 2, (after, 200))
            .unwrap();
        assert!(listing::valid_page(&page, NETWORK, 2, after, 200));
        total += page["agents"].as_array().unwrap().len();
        let Some(last) = page["next_directory_after"].as_str() else {
            break;
        };
        after = last.parse::<Id>().unwrap().serial;
        assert!(!listing::valid_page(&page, NETWORK, 2, after, 200));
    }
    assert_eq!(total, 1151);
}

#[test]
fn directory_cursor_uses_issuer_and_serial_not_names_or_availability() {
    let (_tmp, db) = db();
    let scope = Scope::read(&db).unwrap();
    let mut query = AgentsArgs {
        limit: 1.into(),
        ..Default::default()
    };
    for (slot, stale) in [(1, false), (2, false), (3, true)] {
        let page = scope.list(&query).unwrap();
        let row = &page["agents"][0];
        assert_eq!(row["id"], format!("dh1.{NETWORK}.{slot}.a.1"));
        assert_eq!(row["stale"], stale);
        if slot < 3 {
            assert_eq!(page["next_directory_after"], row["id"]);
            query.directory_after = page["next_directory_after"]
                .as_str()
                .unwrap()
                .to_owned()
                .into();
        } else {
            assert!(page["next_directory_after"].is_null());
        }
    }
    let issued = scope.id(1, Kind::Agent, 1);
    let refusal = denied();
    let code = refusal.code().to_owned();
    assert_eq!(
        scope.cached_status(&issued, refusal).unwrap_err().code(),
        code
    );
    let all = AgentsArgs::default();
    assert_eq!(
        scope.list(&all).unwrap()["agents"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    db.execute(
        "UPDATE dh_peers SET alias='renamed',connected=0 WHERE slot=1",
        [],
    )
    .unwrap();
    let mut q = AgentsArgs {
        node: "renamed".to_owned().into(),
        ..Default::default()
    };
    let row = scope.list(&q).unwrap();
    assert_eq!(row["agents"][0]["id"], format!("dh1.{NETWORK}.1.a.1"));
    assert_eq!(row["agents"][0]["stale"], true);
    q.directory_after = format!("dh1.{NETWORK}.2.a.1").into();
    assert!(scope.list(&q).is_err());
    db.execute("UPDATE dh_peers SET seen=seen-?1 WHERE slot=1", [TTL + 1])
        .unwrap();
    assert_eq!(
        scope.list(&all).unwrap()["agents"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn local_translation_checks_typed_addresses_without_rewriting_payloads() {
    let (_tmp, db) = db();
    let scope = Scope::read(&db).unwrap();
    let agent = format!("dh1.{NETWORK}.2.a.1");
    let mut value = json!({"agent":{"id":LOCAL,"parent_id":LOCAL},"body":{"agent_id":LOCAL},"options":{"target":LOCAL},"request_id":LOCAL});
    scope.output(&mut value, "").unwrap();
    assert_eq!(value["agent"]["id"], agent);
    assert_eq!(value["agent"]["parent_id"], agent);
    assert_eq!(value["options"]["target"], LOCAL);
    assert_eq!(value["body"]["agent_id"], LOCAL);
    assert_eq!(value["request_id"], LOCAL);
    for bad in [
        LOCAL.into(),
        format!("local.{NETWORK}.2.a.{LOCAL}"),
        agent.replace(".2.", ".1."),
        agent.replace(".a.", ".f."),
        agent.replace(NETWORK, &"0".repeat(32)),
    ] {
        assert!(
            scope
                .input(&mut json!({"op":"send","target":bad}), false)
                .is_err()
        );
    }
    let mut batch = json!({"op":"batch","operations":[{"op":"send","target":agent,"body":agent},{"op":"status","target":"@parent"}]});
    scope.input(&mut batch, true).unwrap();
    assert_eq!(batch["operations"][0]["target"], LOCAL);
    assert_eq!(batch["operations"][0]["body"], agent);
    for (kind, op, name, prefix) in [
        ("j", "read", "target", "join:"),
        ("f", "read", "target", "artifact:"),
        ("m", "message_result", "message_id", ""),
        ("p", "respond", "approval_id", ""),
        ("f", "output", "id", ""),
    ] {
        let mut input = json!({"op":op,(name):format!("{prefix}local.{NETWORK}.2.{kind}.{LOCAL}")});
        scope.input(&mut input, false).unwrap();
        assert_eq!(input[name], format!("{prefix}{LOCAL}"));
    }
}

#[test]
fn status_handoffs_and_turns_round_trip_without_touching_tool_evidence() {
    let (_tmp, db) = db();
    let scope = Scope::read(&db).unwrap();
    let agent = format!("dh1.{NETWORK}.2.a.1");
    for (slot, serial) in [("first", 5), ("second", 6)] {
        db.execute(
            "INSERT INTO dh_turn_names VALUES(?1,'turn-1',?2)",
            params![slot, serial],
        )
        .unwrap();
        let mut status = json!({"agent":{"id":LOCAL,"open_joins":[LOCAL],"branch_dependents":[LOCAL],
           "execution_id":slot,"turn_id":"turn-1","branch":{"source":LOCAL,"source_execution":LOCAL}}});
        scope.output(&mut status, "").unwrap();
        let a = &status["agent"];
        assert_eq!(a["branch"]["source"], agent);
        assert_eq!(a["branch_dependents"][0], agent);
        assert_eq!(a["turn_id"], format!("dh1.{NETWORK}.2.t.{serial}"));
        let mut read =
            json!({"op":"read","target":format!("join:{}",a["open_joins"][0].as_str().unwrap())});
        scope.input(&mut read, true).unwrap();
        assert_eq!(read["target"], format!("join:{LOCAL}"));
    }
    let evidence = json!({"arguments":{"target":LOCAL},"agent_id":LOCAL});
    let mut event =
        json!({"type":"branch_failed","data":{"source":LOCAL,"item":evidence,"reply":evidence}});
    scope.output(&mut event, "").unwrap();
    assert_eq!(event["data"]["source"], agent);
    assert_eq!(event["data"]["item"], evidence);
    assert_eq!(event["data"]["reply"], evidence);
}

#[test]
fn generated_branch_redirect_and_continuation_fields_match_catalog_ids() {
    let (_tmp, db) = db();
    let scope = Scope::read(&db).unwrap();
    db.execute("INSERT INTO dh_ids VALUES('m',?1,2,11)", [LOCAL])
        .unwrap();
    db.execute("INSERT INTO dh_turn_names VALUES('run','t',20)", [])
        .unwrap();
    let mut value = json!({"events":[
        {"type":"branch_requested","data":{"source":LOCAL}},
        {"type":"redirect_accepted","data":{"id":LOCAL}}],
        "agent":{"execution_id":"run","auth_cutoff_turn":"t","auth_switch_pending":{"continuation":{"input":LOCAL,"message":LOCAL}}}});
    scope.output(&mut value, "").unwrap();
    assert_eq!(
        value["events"][0]["data"]["source"],
        format!("dh1.{NETWORK}.2.a.1")
    );
    assert_eq!(
        value["agent"]["auth_cutoff_turn"],
        format!("dh1.{NETWORK}.2.t.20")
    );
    let message = format!("dh1.{NETWORK}.2.m.11");
    assert_eq!(value["events"][1]["data"]["id"], message);
    for key in ["input", "message"] {
        assert_eq!(
            value["agent"]["auth_switch_pending"]["continuation"][key],
            message
        );
    }
}

#[test]
fn sender_and_fork_point_use_the_source_execution_even_if_the_native_name_repeats() {
    let (_tmp, db) = db();
    let scope = Scope::read(&db).unwrap();
    db.execute(
        "INSERT INTO dh_turn_names VALUES('origin','turn-1',9),('child','turn-1',10)",
        [],
    )
    .unwrap();
    db.execute("INSERT INTO agents(id,data,process_options,auth_checked_revision,task_outcome,expired,auth,state,execution_id,turn_id)
        VALUES('other','{}','{}',0,'open',0,'demo','running','origin','turn-1')",[]).unwrap();
    db.execute(
        "INSERT INTO branches(agent,source,source_thread,source_execution,source_turn,phase)
        VALUES(?1,'other','thread','origin','turn-1','bound')",
        [LOCAL],
    )
    .unwrap();
    db.execute(
        "UPDATE agents SET execution_id='origin',turn_id='turn-1' WHERE id=?1",
        [LOCAL],
    )
    .unwrap();
    db.execute("INSERT INTO messages(id,sender,recipient,body,state) VALUES('message',?1,?1,'body','accepted')",[LOCAL]).unwrap();
    db.execute(
        "INSERT INTO deliveries(message_id,sender_turn) VALUES('message','turn-1')",
        [],
    )
    .unwrap();
    db.execute(
        "UPDATE agents SET execution_id='child' WHERE id=?1",
        [LOCAL],
    )
    .unwrap();
    let mut response = json!({"events":[
        {"agent_id":LOCAL,"type":"branch_ready","execution_id":"child","data":{"source":"other","source_turn":"turn-1"}},
        {"type":"message_accepted","execution_id":"child","data":{"sender":LOCAL,"id":"message","sender_turn_id":"turn-1"}}],
        "agent":{"id":LOCAL,"last_finished_turn":{"execution":"child","turn":"turn-1","message":null}}});
    scope.output(&mut response, "").unwrap();
    let address = format!("dh1.{NETWORK}.2.t.9");
    assert_eq!(response["agent"]["last_finished_turn"]["turn"], address);
    assert_eq!(response["events"][0]["data"]["source_turn"], address);
    assert_eq!(response["events"][1]["data"]["sender_turn_id"], address);
}

#[test]
fn fork_points_freeze_the_producing_turn_across_restarts_and_nested_branches() {
    for enrolled in [true, false] {
        let (_tmp, db) = db();
        let scope = Scope::read(&db).unwrap();
        let native = "turn-1";
        if enrolled {
            db.execute("INSERT INTO dh_turn_names VALUES('first','turn-1',101)", [])
                .unwrap();
        }
        db.execute("UPDATE agents SET data=json_object('last_finished_turn',json_object('execution','first','message','consumed','turn',?1)), execution_id='second'",[native]).unwrap();
        let mut source = LOCAL;
        for (child, worker) in [("child", "second"), ("grandchild", "child")] {
            db.execute("INSERT INTO agents(id,data,process_options,auth_checked_revision,task_outcome,expired,auth,state,execution_id)
                VALUES(?1,json_object('last_finished_turn',json_object('execution',?1,'message',null,'turn',?2)),'{}',0,'open',0,'demo','idle',?1)",params![child,native]).unwrap();
            db.execute("INSERT INTO branches(agent,source,source_thread,source_execution,source_turn,phase)
                VALUES(?1,?2,'thread',?3,?4,'bound')",params![child,source,worker,native]).unwrap();
            source = child;
        }
        db.execute("INSERT INTO dh_turn_names VALUES('second','turn-1',102),('child','turn-1',103),('grandchild','turn-1',104)",[]).unwrap();
        for child in ["child", "grandchild"] {
            let mut reply = json!({"agent":{"id":child,"branch":{"source_execution":"second","source_turn":native},
                "last_finished_turn":{"message":null,"turn":native,"execution":child}},
                "events":[{"type":"branch_context_dropped","agent_id":child,"execution_id":child,"data":{"source_turn":native}}]});
            scope.output(&mut reply, "").unwrap();
            let expected = if enrolled {
                format!("dh1.{NETWORK}.2.t.101")
            } else {
                native.to_owned()
            };
            assert_eq!(reply["agent"]["last_finished_turn"]["turn"], expected);
            assert_eq!(reply["agent"]["branch"]["source_turn"], expected);
            assert_eq!(reply["events"][0]["data"]["source_turn"], expected);
        }
        let fake = format!("dh1.{NETWORK}.2.t.104");
        db.execute("INSERT INTO dh_turn_names VALUES('first',?1,105)", [&fake])
            .unwrap();
        let mut turn = json!({"execution_id":"first","turn_id":fake});
        scope.output(&mut turn, "").unwrap();
        assert_eq!(turn["turn_id"], format!("dh1.{NETWORK}.2.t.105"));
    }
}

#[test]
fn enrollment_requires_unambiguous_id_fields_and_one_control_request_key() {
    let (_tmp, db) = db();
    let scope = Scope::read(&db).unwrap();
    for (field, op) in [
        ("target", "send"),
        ("agent", "approvals"),
        ("from_agent", "spawn"),
        ("id", "output"),
        ("approval_id", "respond"),
        ("root", "tree"),
        ("message_id", "message_result"),
        ("parent", "agents"),
    ] {
        for value in [
            LOCAL,
            "PRIVATE",
            "dh1.ffffffffffffffffffffffffffffffff.1.o.7",
        ] {
            let mut raw = json!({"op":op,(field):value});
            let error = scope.input(&mut raw, false).unwrap_err();
            assert_eq!(error.code(), "invalid_value");
        }
    }
    for key in [json!("same"), json!("other"), json!(7), Value::Null] {
        let raw = json!({"op":"send","target":format!("dh1.{NETWORK}.3.a.7"),"body":"x","request_id":key});
        assert!(
            RequestEnvelope::new(raw)
                .remote_fields(Op::Send, &["target", "body"])
                .is_err()
        );
    }
}

#[test]
fn batch_members_translate_only_identity_fields_for_their_operation() {
    let (_tmp, db) = db();
    let scope = Scope::read(&db).unwrap();
    for operation in ["send", "terminate", "spawn"] {
        for key in ["approval_id", "parent", "message_id", "root", "agent", "id"] {
            let mut raw = json!({"op":"batch","operations":[{"op":operation,(key):"PRIVATE"}]});
            scope.input(&mut raw, false).unwrap();
            assert_eq!(raw["operations"][0][key], "PRIVATE");
        }
    }
}
