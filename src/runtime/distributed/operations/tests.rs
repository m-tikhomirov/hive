use super::*;
use crate::runtime::test_support::{AgentBuilder, CoreBuilder};

const NET: &str = "11112222333344445555666677778888";
const LOCAL: &str = "abcdefab-abcd-4def-8def-abcdefabcdef";

fn owner() -> (tempfile::TempDir, Core) {
    let root = crate::runtime::test_directory();
    let workspace = root.path().canonicalize().unwrap().join("project");
    std::fs::create_dir(&workspace).unwrap();
    let mut config=crate::config::Config::parse(&json!({
        "auth_profiles":{"main":{"provider":"codex","method":"subscription"}},
        "roles":{"test":{"auth":"main","model":"gpt-5.6-sol","sandbox":"read-only"}},
        "distributed":{"projects":{"api":{"cwd":workspace,"roles":["test"],"sandbox":"read-only"}},
            "grants":[{"peer":1,"project":"api","allow":["interrupt","stop","spawn","resume","history","output","approvals"],"sandbox":"read-only"}]}
    }).to_string()).unwrap();
    config.loaded = Some(crate::config::ConfigurationIdentity {
        path: "config".into(),
        sha256: "a".repeat(64),
    });
    let core = CoreBuilder::new(root.path()).configured(config).build();
    let db = core.store().distributed();
    db.execute(
        "INSERT INTO dh_node VALUES(1,?1,2,'anchor','key',0,1,NULL,0,10000)",
        [NET],
    )
    .unwrap();
    db.execute("INSERT INTO dh_peers(slot,alias,operator,revision) VALUES(1,'master',1,1),(2,'worker',0,1)",[]).unwrap();
    core.store()
        .save(
            &AgentBuilder::new(LOCAL)
                .configure(|a| {
                    a.cwd = workspace.clone();
                    a.execution_id = Some("e".into());
                    a.turn_id = Some("first".into());
                })
                .build(),
        )
        .unwrap();
    db.execute("INSERT INTO dh_exports VALUES(1,?1)", [LOCAL])
        .unwrap();
    (root, core)
}
fn interrupt(core: &Core) -> Intent {
    let target = crate::federation::directory::agent_id(core.store().distributed(), LOCAL).unwrap();
    Intent {
        agent: None,
        ceiling: Sandbox::ReadOnly,
        change: Change::Control {
            target,
            action: Permission::Interrupt,
        },
    }
}
fn prepare(core: &Core, intent: &Intent) -> Token {
    let Reply::Prepared { nonce } = core
        .prepare_peer(1, &intent.descriptor(), &digest(intent).unwrap())
        .unwrap()
    else {
        panic!()
    };
    Token {
        id: Id {
            federation: NET.into(),
            issuer: 1,
            serial: 27,
            kind: Kind::Operation,
        },
        nonce,
        digest: digest(intent).unwrap(),
    }
}
#[test]
fn sealed_and_expired_controls_cannot_apply_to_a_later_turn() {
    let (_root, mut core) = owner();
    let intent = interrupt(&core);
    let token = prepare(&core, &intent);
    let (caller, request) = core.prepare_dispatch(1, &token, intent.clone()).unwrap();
    let mut changed = intent.clone();
    let Change::Control { action, .. } = &mut changed.change else {
        panic!()
    };
    *action = Permission::Stop;
    assert!(core.prepare_dispatch(1, &token, changed).is_err());
    let mut target = core.store().agent(LOCAL).unwrap();
    target.turn_id = Some("later".into());
    core.store().save(&target).unwrap();
    assert!(
        core.dispatch(&caller, "op", &request, &Facts::default())
            .is_err()
    );
    assert!(core.store().agent(LOCAL).unwrap().control.is_none());
    let token = prepare(&core, &intent);
    let scope = Scope::read(core.store().distributed()).unwrap();
    scope
        .db
        .execute("UPDATE dh_permits SET expires=0", [])
        .unwrap();
    assert!(core.prepare_dispatch(1, &token, intent.clone()).is_err());
    let token = prepare(&core, &intent);
    scope
        .record_decision(
            &token,
            &Decision::Refused {
                reason: Refusal::Stale,
            },
        )
        .unwrap();
    assert!(core.prepare_dispatch(1, &token, intent).is_err());
    assert!(matches!(
        scope.decision(&token).unwrap(),
        Some(Decision::Refused {
            reason: Refusal::Stale
        })
    ));
}
#[test]
fn coordinator_cannot_exercise_operator_grants_or_borrow_them_via_role() {
    let (_root, core) = owner();
    let mut intent = interrupt(&core);
    intent.agent = Some(Id {
        federation: NET.into(),
        issuer: 1,
        serial: 5,
        kind: Kind::Agent,
    });
    assert!(
        core.prepare_peer(1, &intent, &digest(&intent).unwrap())
            .is_err()
    );
    intent.change = Change::Spawn {
        project: "api".into(),
        role: "test".into(),
        body: "work".into(),
        name: None,
        sandbox: None,
    };
    assert!(
        core.prepare_peer(1, &intent, &digest(&intent).unwrap())
            .is_err()
    );
    intent.agent = None;
    assert!(
        core.prepare_peer(2, &intent, &digest(&intent).unwrap())
            .is_err()
    );
}

#[test]
fn project_binding_refuses_replacements_and_noncanonical_workspaces() {
    use std::fs;
    let (_root, core) = owner();
    let intent = Intent {
        agent: None,
        ceiling: Sandbox::ReadOnly,
        change: Change::Spawn {
            project: "api".into(),
            role: "test".into(),
            name: None,
            body: "review".into(),
            sandbox: None,
        },
    };
    let token = prepare(&core, &intent);
    assert!(core.prepare_dispatch(1, &token, intent.clone()).is_ok());
    let mut resume = interrupt(&core);
    if let Change::Control { action, .. } = &mut resume.change {
        *action = Permission::Resume;
    }
    let resume_token = prepare(&core, &resume);
    let cwd = &core.config().distributed.projects["api"].cwd;
    let original = cwd.with_extension("moved");
    fs::rename(cwd, &original).unwrap();
    fs::create_dir(cwd).unwrap();
    assert!(core.prepare_dispatch(1, &token, intent.clone()).is_err());
    assert!(core.prepare_dispatch(1, &resume_token, resume).is_err());
    fs::remove_dir(cwd).unwrap();
    fs::write(cwd, "regular file").unwrap();
    assert!(
        core.prepare_peer(1, &intent.descriptor(), &digest(&intent).unwrap())
            .is_err()
    );
    fs::remove_file(cwd).unwrap();
    std::os::unix::fs::symlink(original, cwd).unwrap();
    assert!(
        core.prepare_peer(1, &intent.descriptor(), &digest(&intent).unwrap())
            .is_err()
    );
}

#[test]
fn unsolicited_seal_is_read_only_and_authorized_denial_is_replayable() {
    let (_root, core) = owner();
    let intent = interrupt(&core);
    let token = prepare(&core, &intent);
    let s = Scope::read(core.store().distributed()).unwrap();
    let mut fake = token.clone();
    fake.nonce = Uuid::new_v4().to_string();
    s.seal(&fake, Refusal::Stale).unwrap();
    assert!(s.decision(&fake).unwrap().is_none());
    assert!(core.prepare_dispatch(1, &token, intent).is_ok());
    s.seal(&token, Refusal::InvalidResponse).unwrap();
    let reply = s.seal(&token, Refusal::Stale).unwrap();
    assert!(matches!(
        reply,
        Decision::Refused {
            reason: Refusal::InvalidResponse
        }
    ));
}

#[test]
fn project_history_excludes_unverified_notices_of_any_size() {
    let (_root, core) = owner();
    let store = core.store();
    let agent = store.agent(LOCAL).unwrap();
    for body in ["private-provider-diagnostic".into(), "secret".repeat(32768)] {
        store
            .assistant_output(&agent, None, json!({"text":body}), false)
            .unwrap();
    }
    let s = Scope::read(store.distributed()).unwrap();
    let target = crate::federation::directory::agent_id(s.db, LOCAL).unwrap();
    let Reply::View { value } = s
        .project_view(
            store,
            &core.config().distributed,
            1,
            Operation::History {
                target,
                after: 0,
                limit: 10,
            },
        )
        .unwrap()
    else {
        panic!()
    };
    let rows = value["events"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|e| e["data"] == json!({})));
}
#[test]
fn temporary_refusals_close_only_the_sealed_operation() {
    let (_root, core) = owner();
    let scope = Scope::read(core.store().distributed()).unwrap();
    let token = prepare(&core, &interrupt(&core));
    let reason = Refusal::from_error(&Error::agent_releasing(
        "The prior execution is still finishing cleanup; retry resume after it releases ownership.",
    ));
    scope.seal(&token, reason).unwrap();
    // A retry after cleanup, even one trying to seal with a different
    // reason, sees the original final decision and must use a new key.
    let Decision::Refused { reason } = scope.seal(&token, Refusal::Busy).unwrap() else {
        panic!()
    };
    let error = reason.error();
    assert_eq!(error.code(), "agent_releasing");
    assert!(error.message().contains("request ID is closed"));
}

#[test]
fn local_only_approvals_do_not_consume_a_page_or_leak_through_its_cursor() {
    let (_root, core) = owner();
    let store = core.store();
    let db = store.distributed();
    let ids = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
    for (index, id) in (0_i64..).zip(&ids) {
        db.execute("INSERT INTO approvals(id,agent,execution,turn,title,message,destructive,state,created_at,closed_at)
            VALUES(?1,?2,'execution','turn','title','question',0,'withdrawn',?3,4)",params![id.to_string(),LOCAL,index+1]).unwrap();
    }
    db.execute(
        "DELETE FROM dh_ids WHERE kind='p' AND local=?1",
        [ids[0].to_string()],
    )
    .unwrap();
    let scope = Scope::read(db).unwrap();
    let target = crate::federation::directory::agent_id(db, LOCAL).unwrap();
    let mut after = None;
    for (time, expected) in [(2, ids[1]), (3, ids[2])] {
        let Reply::View { value } = scope
            .project_view(
                store,
                &core.config().distributed,
                1,
                Operation::Approvals {
                    target: target.clone(),
                    all: true,
                    limit: 1,
                    after,
                },
            )
            .unwrap()
        else {
            panic!()
        };
        let public = scope.qualified(&expected.to_string(), "p").unwrap();
        assert!(!value.to_string().contains("local."), "{value}");
        assert_eq!(value["approvals"][0]["id"], public);
        if time == 2 {
            assert_eq!(value["next_after"]["id"], public, "{value}");
        }
        after = Some((time, public.parse().unwrap()));
    }
}

#[test]
fn only_a_bound_decision_settles_an_attempted_mutation() {
    let (_temp, core) = owner();
    let intent = interrupt(&core);
    let token = prepare(&core, &intent);
    for op in [
        Operation::Apply {
            token: token.clone(),
            intent,
        },
        Operation::Seal {
            token: token.clone(),
        },
    ] {
        let reply = |received: Token| {
            Answer::Operation(Box::new(Reply::Decided {
                token: received,
                decision: Box::new(Decision::Control {
                    agent_id: Id {
                        kind: Kind::Agent,
                        ..token.id.clone()
                    },
                    action: Permission::Interrupt,
                }),
            }))
        };
        for unbound in [
            Answer::Denied,
            Answer::ReadFailed,
            Answer::ArtifactUnavailable,
            Answer::InvalidOffset,
            Answer::Operation(Box::new(Reply::ClosedApproval)),
            reply(Token {
                nonce: Uuid::new_v4().to_string(),
                ..token.clone()
            }),
        ] {
            assert_eq!(
                received::answer(&op, Some(unbound)).unwrap_err().code(),
                "daemon_unavailable"
            );
        }
        assert!(received::answer(&op, Some(reply(token.clone()))).is_ok());
    }
}
