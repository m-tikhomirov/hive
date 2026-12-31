use super::*;
use crate::runtime::{open_for_enrollment, test_directory};
use std::collections::HashSet;
use tokio::net::{TcpListener, TcpStream};

struct Network {
    dir: tempfile::TempDir,
    roots: Vec<PathBuf>,
    key: String,
    roster: PathBuf,
    authority: PathBuf,
}
impl Network {
    fn new(count: usize) -> Self {
        Self::with_operator(count, false)
    }
    fn with_operator(count: usize, operator: bool) -> Self {
        Self::using(count, operator, None)
    }
    fn using(count: usize, operator: bool, address: Option<SocketAddr>) -> Self {
        let dir = test_directory();
        let home = dir.path().canonicalize().unwrap();
        let authority = home.join("ledger");
        let roster = home.join("roster.json");
        let create = run(
            &home,
            &Command::Init {
                authority: authority.clone(),
            },
        )
        .unwrap();
        let key = create["authority_key"].as_str().unwrap().to_owned();
        let mut roots = vec![];
        for n in 1..=count {
            let identity = home.join(format!("key{n}"));
            let public = run(&home, &Command::Keygen { identity }).unwrap();
            let cert = public["certificate"].as_str().unwrap().to_owned();
            let admit = Command::Admit {
                authority: authority.clone(),
                alias: format!("worker-{n}"),
                address: address
                    .unwrap_or_else(|| format!("127.0.0.1:{}", 18000 + n).parse().unwrap()),
                certificate: cert,
                operator,
            };
            run(&home, &admit).unwrap();
            assert!(run(&home, &admit).is_err());
            roots.push(home.join(format!("state{n}")));
        }
        run(
            &home,
            &Command::Roster {
                authority: authority.clone(),
                out: roster.clone(),
            },
        )
        .unwrap();
        for (i, root) in roots.iter().enumerate() {
            let cmd = Command::Join {
                identity: home.join(format!("key{}", i + 1)),
                roster: roster.clone(),
                authority_key: key.clone(),
            };
            run(root, &cmd).unwrap();
            assert_eq!(run(root, &cmd).unwrap()["slot"], i + 1);
        }
        Self {
            dir,
            roots,
            key,
            roster,
            authority,
        }
    }
    fn open(&self, i: usize) -> Result<(rusqlite::Connection, Installation)> {
        let path = self.roots[i].join("runtime/runtime.sqlite");
        let mut db = open_for_enrollment(&path)?;
        let node = Installation::admit(&path, &mut db)?.unwrap();
        Ok((db, node))
    }
}
#[test]
fn eleven_namespaces_survive_restarts() {
    let net = Network::new(11);
    let mut global = HashSet::new();
    std::thread::scope(|scope| {
        let mut jobs = vec![];
        for i in 0..11 {
            let net = &net;
            jobs.push(scope.spawn(move||{
                let mut addresses=vec![];
                for id in ["same-local-id","next-local-id"]{
                    let (db,_node)=net.open(i).unwrap();
                    db.execute("INSERT INTO agents(id,data,process_options,auth_checked_revision,task_outcome,expired,auth,state) VALUES(?1,'{}','{}',0,'open',0,'demo','idle')",[id]).unwrap();
                    let address=db.query_row("SELECT 'dh1.'||federation||'.'||issuer||'.'||kind||'.'||serial
                        FROM dh_ids,dh_node WHERE kind='a' AND local=?1",[id],|r|r.get::<_,String>(0)).unwrap();
                    addresses.push(address.parse::<id::Id>().unwrap());
                    assert!(net.open(i).is_err());
                }
                assert!(addresses[1].serial>addresses[0].serial+1);
                addresses
            }));
        }
        for job in jobs {
            for id in job.join().unwrap() {
                assert!(global.insert(id));
            }
        }
    });
    assert_eq!(global.len(), 22);
}
#[test]
fn signatures_and_retirement_are_enforced() {
    let net = Network::new(2);
    let mut signed: authority::Signed = load(&net.roster).unwrap();
    assert!(signed.verify(&net.key).is_ok());
    signed.payload = B64.encode(b"{}");
    assert!(signed.verify(&net.key).is_err());
    let root = &net.roots[0];
    run(
        root,
        &Command::Retire {
            authority: net.authority.clone(),
            slot: 2,
        },
    )
    .unwrap();
    let out = net.roster.with_extension("next");
    run(
        root,
        &Command::Roster {
            authority: net.authority.clone(),
            out: out.clone(),
        },
    )
    .unwrap();
    let refresh = Command::Refresh {
        roster: out,
        new_key: None,
    };
    run(root, &refresh).unwrap();
    assert!(run(&net.roots[1], &refresh).is_err());
    assert!(
        run(
            root,
            &Command::Refresh {
                roster: net.roster.clone(),
                new_key: None
            }
        )
        .is_err()
    );
    assert_eq!(nodes(root).unwrap()["nodes"][1]["retired"], true);
    run(root, &Command::Pause).unwrap();
    assert!(net.open(0).unwrap().1.mesh.is_none());
    run(root, &Command::Resume).unwrap();
    assert!(net.open(0).unwrap().1.mesh.is_some());
    run(root, &Command::Fence).unwrap();
    assert!(net.open(0).is_err());
    assert!(run(root, &Command::Resume).is_err());
}
#[test]
fn a_new_signed_membership_keeps_offline_inventory_only_for_surviving_slots() {
    let net = Network::new(3);
    let (db, _node) = net.open(0).unwrap();
    let signed: Signed = load(&net.roster).unwrap();
    let mut roster = signed.verify(&net.key).unwrap();
    for slot in [2, 3] {
        let record = json!({"projects":{"api":{"sandbox":"read-only","roles":["reviewer"]}},
            "operations":["spawn","comb"],"combs":[{"id":format!("dh1.{}.{slot}.c.4",roster.federation),
                "binding":uuid::Uuid::new_v4(),"name":"design"}]});
        let inv: directory::Inventory = serde_json::from_value(record).unwrap();
        inv.install(&db, slot).unwrap();
    }
    db.execute("UPDATE dh_peers SET seen=100,connected=1", [])
        .unwrap();
    roster.members[2].retired = true;
    roster.members[1].alias = "renamed".to_owned();
    roster.revision += 1;
    db.execute("UPDATE dh_node SET revision=?1", [roster.revision])
        .unwrap();
    directory::reconcile(&db, &roster).unwrap();
    let rows = directory::members(&db, false).unwrap();
    assert_eq!(rows.len(), 2);
    let kept = &rows[1];
    assert_eq!(kept["alias"], "renamed");
    assert_eq!(kept["online"], false);
    assert_eq!(kept["observed_at"], 100);
    assert_eq!(kept["projects"]["api"]["roles"][0], "reviewer");
    assert_eq!(kept["combs"][0]["name"], "design");
    assert_eq!(
        db.query_row("SELECT count(*) FROM dh_peers WHERE slot=3", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
#[test]
fn roster_relay_rejects_forgery_and_recovers_after_anchor_publication() {
    use sha2::{Digest as _, Sha256};
    let net = Network::new(3);
    let (db, node) = net.open(0).unwrap();
    let mesh = node.mesh.as_ref().unwrap();
    let old: Signed = load(&net.roster).unwrap();
    let revision = old.verify(&net.key).unwrap().revision;
    let path = net.dir.path().join("key1/enrollment.json");
    let before = std::fs::read(&path).unwrap();
    assert!(
        mesh.queue_roster(old, revision, "different", &mut "roster_rejected")
            .is_err()
    );
    let successor = net.roster.with_extension("retired");
    run(
        &net.roots[0],
        &Command::Retire {
            authority: net.authority.clone(),
            slot: 3,
        },
    )
    .unwrap();
    run(
        &net.roots[0],
        &Command::Roster {
            authority: net.authority.clone(),
            out: successor.clone(),
        },
    )
    .unwrap();
    let signed: Signed = load(&successor).unwrap();
    let updated = signed.verify(&net.key).unwrap();
    let hash = format!("{:x}", Sha256::digest(encode(&updated).unwrap()));
    let mut bad = signed.clone();
    bad.signature = B64.encode([0; 64]);
    let mut phase = "roster_rejected";
    assert!(
        mesh.queue_roster(bad, updated.revision, &hash, &mut phase)
            .is_err()
    );
    assert!(
        mesh.queue_roster(signed.clone(), updated.revision + 1, &hash, &mut phase)
            .is_err()
    );
    assert!(
        mesh.queue_roster(signed.clone(), updated.revision, "bad", &mut phase)
            .is_err()
    );
    assert_eq!(phase, "roster_rejected");
    mesh.queue_roster(signed.clone(), updated.revision, &hash, &mut phase)
        .unwrap();
    assert_eq!(phase, "roster_queued");
    assert_eq!(std::fs::read(path).unwrap(), before);
    let current = |db: &rusqlite::Connection| {
        db.query_row("SELECT revision FROM dh_node", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    assert_eq!(current(&db), revision);
    let tx = db.unchecked_transaction().unwrap();
    node.install_update(&tx, signed).unwrap();
    tx.rollback().unwrap();
    assert_eq!(current(&db), revision);
    drop((db, node));
    let (db, _node) = net.open(0).unwrap();
    assert_eq!(current(&db), updated.revision);
    assert!(
        db.query_row("SELECT retired FROM dh_streams WHERE peer=3", [], |r| r
            .get::<_, bool>(0))
            .unwrap()
    );
}

#[tokio::test]
async fn signed_members_authenticate_on_the_connected_stream() {
    let net = Network::new(3);
    let a = net.open(0).unwrap().1.mesh.unwrap();
    let b = net.open(1).unwrap().1.mesh.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    for slot in [2, 3] {
        let (left, right) = tokio::join!(
            async {
                a.handshake(TcpStream::connect(address).await.unwrap(), Some(slot))
                    .await
            },
            async { b.handshake(listener.accept().await.unwrap().0, None).await }
        );
        if slot == 2 {
            assert_eq!(left.unwrap().1, 2);
            assert_eq!(right.unwrap().1, 1);
        } else {
            assert!(left.is_err() && right.is_err());
        }
    }
}

#[test]
fn reservations_burn_on_rollback_and_privileged_nodes_never_host_workers() {
    let net = Network::new(1);
    let (db, node) = net.open(0).unwrap();
    let ceiling = db
        .query_row("SELECT ceiling FROM dh_node", [], |r| r.get::<_, i64>(0))
        .unwrap();
    // Simulate losing the last SQLite commit after the external barrier.
    db.execute("UPDATE dh_node SET used=0,ceiling=0", [])
        .unwrap();
    drop((db, node));
    let (db, node) = net.open(0).unwrap();
    assert_eq!(
        db.query_row("SELECT used FROM dh_node", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        ceiling
    );
    db.execute("UPDATE dh_node SET operator=1", []).unwrap();
    assert!(db.execute("INSERT INTO agents(id,data,process_options,auth_checked_revision,task_outcome,expired,auth,state)
        VALUES('test','{}','{}',0,'open',0,'demo','idle')",[]).is_err());
    db.execute("UPDATE dh_node SET used=ceiling", []).unwrap();
    let anchor = net.roots[0].parent().unwrap().join("key1/enrollment.json");
    std::fs::rename(&anchor, anchor.with_extension("saved")).unwrap();
    assert!(node.ensure_capacity(&db).is_err());
    drop((db, node));
    assert!(net.open(0).is_err());
}
#[test]
fn session_local_provider_ids_never_identify_turns() {
    let net = Network::new(1);
    let (db, _node) = net.open(0).unwrap();
    db.execute("INSERT INTO agents(id,data,process_options,auth_checked_revision,task_outcome,expired,auth,state)
        VALUES('agent','{}','{}',0,'open',0,'demo','idle')",[]).unwrap();
    for execution in ["first", "second"] {
        db.execute("UPDATE agents SET data=json_object('reserved_turn',json_object('message_id','message')),execution_id=?1,turn_id='turn-1'",[execution]).unwrap();
        db.execute("UPDATE agents SET data=json_set(data,'$.last_attempted_turn',json_object('message','message','execution',execution_id))",[]).unwrap();
    }
    assert_eq!(
        db.query_row(
            "SELECT count(DISTINCT serial) FROM dh_ids WHERE kind IN ('t','e')",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        4
    );
    db.execute("DELETE FROM agents", []).unwrap();
    assert!(db.execute("INSERT INTO agents(id,data,process_options,auth_checked_revision,task_outcome,expired,auth,state)
        VALUES('agent','{}','{}',0,'open',0,'demo','idle')",[]).is_err());
}

#[test]
fn a_rotated_key_cannot_bootstrap_a_second_allocator() {
    let n = Network::new(1);
    let root = &n.roots[0];
    let identity = n.dir.path().join("key1/rotate");
    let cert = run(
        root,
        &Command::Keygen {
            identity: identity.clone(),
        },
    )
    .unwrap();
    run(
        root,
        &Command::Update {
            authority: n.authority.clone(),
            slot: 1,
            address: None,
            alias: None,
            certificate: Some(cert["certificate"].as_str().unwrap().into()),
        },
    )
    .unwrap();
    let roster = n.roster.with_extension("rotated");
    run(
        root,
        &Command::Roster {
            authority: n.authority.clone(),
            out: roster.clone(),
        },
    )
    .unwrap();
    refused_rotation(&n, &roster);
    run(
        root,
        &Command::Refresh {
            roster: roster.clone(),
            new_key: Some(identity.clone()),
        },
    )
    .unwrap();
    assert!(n.open(0).is_ok());
    assert!(
        run(
            &n.dir.path().join("clone"),
            &Command::Join {
                identity,
                roster,
                authority_key: n.key.clone()
            }
        )
        .is_err()
    );
}

#[test]
fn one_key_cannot_claim_a_second_slot_with_another_certificate() {
    let n = Network::new(1);
    let pair = rcgen::KeyPair::generate().unwrap();
    for index in 2..=3u16 {
        let mut params = rcgen::CertificateParams::new(vec![transport::HOST.to_owned()]).unwrap();
        params.serial_number = Some(u64::from(index).into());
        let cert = params.self_signed(&pair).unwrap();
        let admit = Command::Admit {
            authority: n.authority.clone(),
            alias: format!("worker-{index}"),
            address: format!("127.0.0.1:{}", 18000 + index).parse().unwrap(),
            certificate: B64.encode(cert.der()),
            operator: false,
        };
        assert_eq!(run(&n.roots[0], &admit).is_ok(), index == 2);
    }
}

#[test]
fn fencing_a_lost_database_is_repeatable_and_blocks_a_restored_copy() {
    let n = Network::new(1);
    drop(n.open(0).unwrap());
    let root = &n.roots[0];
    let path = root.join("runtime/runtime.sqlite");
    let backup = root.join("before-loss");
    std::fs::rename(&path, &backup).unwrap();
    assert!(nodes(root).is_err());
    assert!(n.open(0).is_err());
    assert!(!path.try_exists().unwrap());
    let binding = root.join("federation/binding.json");
    let saved = binding.with_extension("saved");
    std::fs::rename(&binding, &saved).unwrap();
    assert!(n.open(0).is_err());
    assert!(!path.try_exists().unwrap());
    std::fs::rename(saved, binding).unwrap();
    for cmd in [Command::Fence, Command::Fence, Command::Doctor] {
        assert_eq!(run(root, &cmd).unwrap()["fenced"], true);
    }
    std::fs::rename(backup, &path).unwrap();
    assert!(n.open(0).is_err());
}
#[test]
fn paused_operator_validates_key_and_registered_role() {
    let n = Network::with_operator(1, true);
    let root = &n.roots[0];
    run(root, &Command::Pause).unwrap();
    let (db, node) = n.open(0).unwrap();
    assert!(node.mesh.is_none() && node.operator);
    db.execute("UPDATE dh_node SET operator=0", []).unwrap();
    drop(node);
    assert!(nodes(root).is_err());
    assert!(n.open(0).is_err());
    db.execute("UPDATE dh_node SET operator=1", []).unwrap();
    drop(db);
    let path = n.authority.parent().unwrap().join("key1/enrollment.json");
    let mut record: Value = load(&path).unwrap();
    record["key"]["secret"] = json!(B64.encode(b"wrong"));
    save(&path, &record, true).unwrap();
    assert!(nodes(root).is_err());
    assert!(n.open(0).is_err());
}
#[test]
fn device_renumber_and_lost_bindings_are_distinct() {
    let n = Network::new(1);
    let root = &n.roots[0];
    let anchor = n.authority.parent().unwrap().join("key1/enrollment.json");
    let mut record: Value = load(&anchor).unwrap();
    let device = record["binding"]["device"].as_u64().unwrap();
    record["binding"]["device"] = json!(device ^ 1);
    save(&anchor, &record, true).unwrap();
    assert!(n.open(0).is_err());
    save(
        &root.join("federation/binding.json"),
        &record["binding"],
        true,
    )
    .unwrap();
    let (db, node) = n.open(0).unwrap();
    db.execute("INSERT INTO agents(id,data,process_options,auth_checked_revision,task_outcome,expired,auth,state)
        VALUES('agent','{}','{}',0,'open',0,'demo','idle')",[]).unwrap();
    db.execute("DELETE FROM dh_ids WHERE kind='a'", []).unwrap();
    drop((db, node));
    assert!(n.open(0).is_err());
    assert!(nodes(root).is_err());
}

#[tokio::test]
async fn unavailable_address_retries_without_ending_local_service() {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };
    let busy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = busy.local_addr().unwrap();
    let n = Network::using(1, false, Some(address));
    let (_db, node) = n.open(0).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let running = tokio::spawn(node.mesh.unwrap().serve(stop.clone(), None));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!running.is_finished());
    drop(busy);
    tokio::time::timeout(Duration::from_secs(5), async {
        while TcpStream::connect(address).await.is_err() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    stop.store(true, Ordering::Relaxed);
    running.await.unwrap().unwrap();
}

#[test]
fn enrollment_is_witnessed_before_first_start_and_cannot_lose_a_pointer() {
    let n = Network::with_operator(1, true);
    let root = &n.roots[0];
    assert!(require_worker(root).is_err());
    assert!(operator_only(root).unwrap());
    assert!(replacement_source(root).is_err());
    assert!(doctor_operator(root).unwrap());
    run(root, &Command::Pause).unwrap();
    assert!(operator_only(root).unwrap());
    std::fs::remove_file(root.join("federation/binding.json")).unwrap();
    assert!(nodes(root).is_err());
    assert!(require_worker(root).is_err());
    assert!(n.open(0).is_err());
    files::write(
        &root.join("format"),
        include_bytes!("../compatibility/contracts/v2/state-marker.json"),
        true,
    )
    .unwrap();
    assert!(require_worker(root).is_err());
    assert!(doctor_operator(root).is_err());
}
#[test]
fn stale_ledger_cannot_replace_an_occupied_slot_at_a_higher_revision() {
    let n = Network::new(1);
    let root = &n.roots[0];
    let path = n.authority.join("authority.json");
    let original: Value = load(&path).unwrap();
    let add = |index, slot| {
        let identity = n.authority.parent().unwrap().join(format!("fork{index}"));
        let cert = run(root, &Command::Keygen { identity }).unwrap();
        let admit = Command::Admit {
            authority: n.authority.clone(),
            alias: format!("worker-{slot}"),
            address: format!("127.0.0.1:{}", 18000 + slot).parse().unwrap(),
            certificate: cert["certificate"].as_str().unwrap().to_owned(),
            operator: false,
        };
        run(root, &admit).unwrap();
    };
    let refresh = |name| {
        let out = n.roster.with_extension(name);
        run(
            root,
            &Command::Roster {
                authority: n.authority.clone(),
                out: out.clone(),
            },
        )
        .unwrap();
        run(
            root,
            &Command::Refresh {
                roster: out,
                new_key: None,
            },
        )
    };
    add(1, 2);
    refresh("honest").unwrap();
    save(&path, &original, true).unwrap();
    add(2, 2);
    add(3, 3);
    assert!(refresh("forked").is_err());
    assert_eq!(nodes(root).unwrap()["nodes"].as_array().unwrap().len(), 2);
}
#[test]
fn displacing_a_reservation_does_not_create_a_turn() {
    let n = Network::new(1);
    let (db, _node) = n.open(0).unwrap();
    db.execute("INSERT INTO agents(id,data,process_options,auth_checked_revision,task_outcome,expired,auth,state)
        VALUES('agent','{}','{}',0,'open',0,'demo','idle')",[]).unwrap();
    let reserve = |id| {
        db.execute("UPDATE agents SET execution_id='E',data=json_set(data,'$.reserved_turn',json_object('message_id',?1))",[id]).unwrap()
    };
    reserve("input");
    for id in ["redirect", "input"] {
        reserve(id);
        db.execute("UPDATE agents SET data=json_set(data,'$.last_attempted_turn',json_object('message',?1,'execution',execution_id))",[id]).unwrap();
        db.execute(
            "UPDATE agents SET data=json_remove(data,'$.reserved_turn')",
            [],
        )
        .unwrap();
    }
    assert_eq!(
        db.query_row("SELECT count(*) FROM dh_ids WHERE kind='t'", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "Compare ordered directory snapshots across one continuous enrollment"
)]
fn automatic_directory_is_bounded_and_replaces_old_rows_on_resync() {
    use super::directory::*;
    let net = Network::new(3);
    let (a, _a) = net.open(0).unwrap();
    let (b, _b) = net.open(1).unwrap();
    let (c, _c) = net.open(2).unwrap();
    for db in [&a, &b] {
        for k in 0..65 {
            db.execute("INSERT INTO agents(id,data,process_options,auth_checked_revision,task_outcome,expired,auth,state)
            VALUES(?1,json_object('tool_catalog',3,'name','duplicate','role','reviewer'),'{}',0,'open',0,'demo','idle')",[k.to_string()]).unwrap();
        }
    }
    let original = agent_id(&a, "0").unwrap();
    let network = &original.federation;
    assert_ne!(original, agent_id(&b, "0").unwrap());
    let mut published = Publisher::default();
    let mut receive = Receiver::default();
    let pages = |p: &mut Publisher, slot| {
        let (policy, view) = projection(&a, slot).unwrap();
        p.pages(network, 1, policy, view).unwrap()
    };
    let count = |db: &rusqlite::Connection| {
        db.query_row("SELECT count(*) FROM dh_directory", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
    };
    let mut first = pages(&mut published, 2).into_iter();
    assert!(
        receive
            .accept(network, 1, first.next().unwrap())
            .unwrap()
            .is_none()
    );
    assert_eq!(count(&b), 0);
    receive
        .accept(network, 1, first.next().unwrap())
        .unwrap()
        .unwrap()
        .install(&b, 1)
        .unwrap();
    assert_eq!(count(&b), 65);
    a.execute("UPDATE agents SET state='stopped' WHERE id='1'", [])
        .unwrap();
    let delta = pages(&mut published, 2).pop().unwrap();
    assert_eq!(serde_json::to_value(&delta).unwrap()["sequence"], 2);
    receive
        .accept(network, 1, delta)
        .unwrap()
        .unwrap()
        .install(&b, 1)
        .unwrap();
    assert_eq!(nodes(&net.roots[1]).unwrap()["nodes"][0]["online"], true);
    a.execute("DELETE FROM agents WHERE id='1'", []).unwrap();
    let _missed = pages(&mut published, 2);
    let mut fresh = Receiver::default();
    for page in pages(&mut Publisher::default(), 2) {
        if let Some(cut) = fresh.accept(network, 1, page).unwrap() {
            cut.install(&b, 1).unwrap();
        }
    }
    assert_eq!(count(&b), 64);
    a.execute_batch("WITH RECURSIVE n(k) AS (VALUES(65) UNION ALL SELECT k+1 FROM n WHERE k<1100)
       INSERT INTO agents(id,data,process_options,auth_checked_revision,task_outcome,expired,auth,state)
       SELECT CAST(k AS TEXT),json_object('tool_catalog',3,'name','duplicate','role','reviewer'),'{}',0,'open',0,'demo','idle' FROM n;").unwrap();
    // An issued but purged ID has no directory entry. Extraneous IDs
    // must not consume any of the retained-agent page.
    a.execute_batch(
        "WITH RECURSIVE n(k) AS (VALUES(1) UNION ALL SELECT k+1 FROM n WHERE k<5000)
        INSERT INTO dh_ids(kind,local,issuer,serial) SELECT 'm','history-'||k,1,100000+k FROM n;",
    )
    .unwrap();
    let mut third = Receiver::default();
    for page in pages(&mut Publisher::default(), 3) {
        if let Some(cut) = third.accept(network, 1, page).unwrap() {
            cut.install(&c, 1).unwrap();
        }
    }
    assert_eq!(count(&c), 1024);
    let newest = agent_id(&a, "1100").unwrap();
    assert_eq!(
        c.query_row("SELECT max(serial) FROM dh_directory", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        newest.serial
    );
    assert_eq!(agent_id(&a, "0").unwrap(), original);
    assert!(
        Receiver::default()
            .accept(network, 3, pages(&mut Publisher::default(), 2).remove(0))
            .is_err()
    );
    assert!(
        Receiver::default()
            .accept(network, 1, pages(&mut published, 2).pop().unwrap())
            .is_err()
    );
}

#[test]
fn lost_second_snapshot_page_does_not_restore_old_visibility() {
    use super::directory::*;
    let net = Network::new(2);
    let (db, _) = net.open(0).unwrap();
    let network = "12341234123412341234123412341234";
    let summary = Summary {
        approval: None,
        name: None,
        role: None,
        state: "idle".into(),
    };
    let mut publisher = Publisher::default();
    let mut receiver = Receiver::default();
    let first = publisher
        .pages(network, 2, 1, [(1, summary.clone())].into())
        .unwrap()
        .pop()
        .unwrap();
    receiver
        .accept(network, 2, first)
        .unwrap()
        .unwrap()
        .install(&db, 2)
        .unwrap();
    let replacement = (2..67).map(|i| (i, summary.clone())).collect();
    let page = publisher
        .pages(network, 2, 2, replacement)
        .unwrap()
        .remove(0);
    let policy = page.snapshot_start().unwrap();
    assert!(receiver.accept(network, 2, page).unwrap().is_none());
    begin_snapshot(&db, 2, policy).unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM dh_directory", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(begin_snapshot(&db, 2, 1).is_err());
}

#[test]
fn admission_refuses_a_missing_or_swapped_directory_binding() {
    for missing in [true, false] {
        let net = Network::new(1);
        {
            let (db, _node) = net.open(0).unwrap();
            for id in ["a", "b"] {
                db.execute("INSERT INTO agents(id,data,process_options,auth_checked_revision,task_outcome,expired,auth,state)
                    VALUES(?1,'{}','{}',0,'open',0,'demo','idle')",[id]).unwrap();
            }
            if missing {
                db.execute("DELETE FROM dh_retained WHERE local='a'", [])
                    .unwrap();
            } else {
                db.execute_batch(
                    "UPDATE dh_retained SET local='tmp' WHERE local='a';
                  UPDATE dh_retained SET local='a' WHERE local='b';
                  UPDATE dh_retained SET local='b' WHERE local='tmp';",
                )
                .unwrap();
            }
        }
        assert!(net.open(0).is_err());
    }
}

#[test]
fn native_turn_alias_can_only_repeat_for_the_same_claim() {
    let net = Network::new(1);
    let (db, _node) = net.open(0).unwrap();
    db.execute("INSERT INTO agents(id,data,process_options,auth_checked_revision,task_outcome,expired,auth,state)
        VALUES('agent','{}','{}',0,'open',0,'demo','running')",[]).unwrap();
    for m in ["one", "two"] {
        db.execute("INSERT INTO messages(id,sender,recipient,body,state) VALUES(?1,'human','agent','text','accepted')",[m]).unwrap();
        db.execute("INSERT INTO deliveries(message_id) VALUES(?1)", [m])
            .unwrap();
        db.execute("UPDATE agents SET execution_id='exec',data=json_object('last_attempted_turn',json_object('message',?1,'execution','exec'))",[m]).unwrap();
        let bind = || {
            db.execute(
                "UPDATE deliveries SET execution='exec',recipient_turn='same' WHERE message_id=?1",
                [m],
            )
        };
        if m == "one" {
            bind().unwrap();
            bind().unwrap();
        } else {
            assert!(bind().is_err());
        }
    }
    assert_eq!(
        db.query_row(
            "SELECT local FROM dh_turn_names n JOIN dh_ids b ON b.serial=n.serial WHERE b.kind='t'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        r#"["agent","exec","one"]"#
    );
}

#[test]
fn key_and_authority_directories_never_mix() {
    for reverse in [false, true] {
        let base = test_directory();
        let dir = base.path().join("private");
        let init = Command::Init {
            authority: dir.clone(),
        };
        let keygen = Command::Keygen {
            identity: dir.clone(),
        };
        let (first, second) = if reverse {
            (&keygen, &init)
        } else {
            (&init, &keygen)
        };
        run(base.path(), first).unwrap();
        assert!(run(base.path(), second).is_err());
        assert_ne!(
            dir.join("key.json").exists(),
            dir.join("authority.json").exists()
        );
    }
    let base = test_directory();
    let dir = base.path().join("private");
    state::directory(&dir).unwrap();
    std::fs::write(dir.join("unrelated"), b"preserve").unwrap();
    assert!(prepare_private(&dir, "federation init", "--authority").is_err());
    assert!(!dir.join("lock").exists());
    assert!(!dir.join(PRIVATE_MARKER).exists());
}

#[test]
fn invalid_enrollment_never_opens_a_new_state_root() {
    let n = Network::new(1);
    let root = n.dir.path().join("new-state");
    let dir = n.dir.path().join("key1");
    for (authority_key, roster) in [
        ("malformed".to_owned(), n.roster.clone()),
        (B64.encode([0u8; 32]), n.roster.clone()),
        (n.key.clone(), n.dir.path().join("missing")),
    ] {
        let error = run(
            &root,
            &Command::Join {
                authority_key,
                identity: dir.clone(),
                roster,
            },
        )
        .unwrap_err();
        assert!(matches!(error, Error::Input { .. }), "{error:?}");
        assert!(!root.exists());
    }
    assert!(run(&root, &Command::Pause).is_err());
    assert!(!root.exists());
    let before = std::fs::read(n.authority.join("authority.json")).unwrap();
    let update = Command::Update {
        authority: n.authority.clone(),
        slot: 1,
        alias: None,
        address: None,
        certificate: None,
    };
    assert!(run(&root, &update).is_err());
    assert_eq!(
        before,
        std::fs::read(n.authority.join("authority.json")).unwrap()
    );
    let refresh = Command::Refresh {
        roster: n.roster.clone(),
        new_key: None,
    };
    assert!(matches!(
        run(&n.roots[0], &refresh),
        Err(Error::Input { .. })
    ));
}

fn refused_rotation(n: &Network, roster: &std::path::Path) {
    let root = &n.roots[0];
    let identity = n.dir.path().join("key1");
    let anchor = identity.join("enrollment.json");
    let before = std::fs::read(&anchor).unwrap();
    let unrelated = n.dir.path().join("empty");
    state::directory(&unrelated).unwrap();
    let empty = identity.join("empty");
    state::directory(&empty).unwrap();
    let other = identity.join("wrong");
    run(
        root,
        &Command::Keygen {
            identity: other.clone(),
        },
    )
    .unwrap();
    let link = identity.join("link");
    std::os::unix::fs::symlink(identity.join("rotate"), &link).unwrap();
    for (new_key, code) in [
        (None, "missing_argument"),
        (Some(identity.clone()), "invalid_path"),
        (Some(unrelated.clone()), "invalid_path"),
        (Some(empty.clone()), "invalid_path"),
        (Some(identity.join("missing")), "invalid_path"),
        (Some(identity.join("rotate/key.json")), "invalid_path"),
        (Some(link.join("")), "invalid_path"),
        (Some(link.join(".")), "invalid_path"),
        (Some(link), "invalid_path"),
        (Some(other), "invalid_value"),
    ] {
        let err = run(
            root,
            &Command::Refresh {
                roster: roster.to_owned(),
                new_key,
            },
        )
        .unwrap_err();
        assert_eq!(err.code(), code);
        assert_eq!(std::fs::read(&anchor).unwrap(), before);
    }
    let e = run(
        root,
        &Command::Roster {
            authority: unrelated.clone(),
            out: identity.join("unused"),
        },
    )
    .unwrap_err();
    assert_eq!(e.code(), "invalid_path");
    for path in [empty, unrelated] {
        assert!(std::fs::read_dir(path).unwrap().next().is_none());
    }
}

#[test]
#[cfg(feature = "comb")]
fn export_comb_checks_selected_bridge_before_entering_state() {
    use std::os::unix::fs::PermissionsExt;
    let dir = test_directory();
    let cwd = dir.path().canonicalize().unwrap();
    let state = cwd.join("absent");
    let path = cwd.join("bridge.json");
    let cmd = Command::ExportComb {
        name: None,
        knowledge_root: cwd.clone(),
        credential_file: path.clone(),
    };
    for mode in [None, Some(0o644), Some(0o600)] {
        if let Some(mode) = mode {
            std::fs::write(&path, b"{}").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        let err = run(&state, &cmd).unwrap_err();
        assert!(matches!(err, Error::Input { .. }), "{err:?}");
        assert!(!state.exists());
    }
}

#[test]
fn unusable_selected_identity_has_a_field_and_never_creates_state() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let n = Network::new(1);
    let base = n.dir.path();
    let root = base.join("unused");
    let original = base.join("key1/key.json");
    let bytes = std::fs::read(&original).unwrap();
    let mut mismatch: Value = serde_json::from_slice(&bytes).unwrap();
    mismatch["secret"] = json!("broken");
    for case in [
        "mode",
        "symlink",
        "hardlink",
        "lock-mode",
        "lock-symlink",
        "lock-read-only",
        "truncated",
        "secret",
        "newer",
    ] {
        let identity = base.join(case);
        state::directory(&identity).unwrap();
        let path = identity.join("key.json");
        match case {
            "mode" => {
                std::fs::copy(&original, &path).unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
            }
            "symlink" => symlink(&original, &path).unwrap(),
            "hardlink" => std::fs::hard_link(&original, &path).unwrap(),
            "lock-mode" | "lock-read-only" | "lock-symlink" => {
                files::write(&path, &bytes, false).unwrap();
                let lock = identity.join("lock");
                if case == "lock-symlink" {
                    symlink("missing", lock).unwrap();
                } else {
                    files::write(&lock, b"", false).unwrap();
                    let mode = if case == "lock-mode" { 0o644 } else { 0o400 };
                    std::fs::set_permissions(lock, std::fs::Permissions::from_mode(mode)).unwrap();
                }
            }
            "truncated" => files::write(&path, b"{", false).unwrap(),
            "secret" => save(&path, &mismatch, false).unwrap(),
            "newer" => save(&path, &json!({"format":2}), false).unwrap(),
            _ => unreachable!(),
        }
        let error = run(
            &root,
            &Command::Join {
                identity,
                roster: n.roster.clone(),
                authority_key: n.key.clone(),
            },
        )
        .unwrap_err();
        if case == "newer" {
            assert_eq!(error.code(), "newer_format");
        } else {
            assert!(
                matches!(&error,Error::Input{input,..} if input.field()=="--identity"),
                "{case}: {error:?}"
            );
        }
        assert!(!root.exists());
    }
}
