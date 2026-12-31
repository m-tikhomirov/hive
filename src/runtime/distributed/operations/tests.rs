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
        "roles":{"test":{"auth":"main","model":"gpt-5.6-sol","sandbox":"read-only"},"writer":{"auth":"main","model":"gpt-5.6-sol","sandbox":"workspace-write"}},
        "distributed":{"projects":{"api":{"cwd":workspace,"roles":["test","writer"],"sandbox":"read-only"}}}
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
    (root, core)
}
fn interrupt(core: &Core) -> Intent {
    let target = crate::federation::directory::agent_id(core.store().distributed(), LOCAL).unwrap();
    Intent {
        files: Vec::new(),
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
fn any_hosted_agent_can_spawn_but_cannot_interrupt() {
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
        one_shot: false,
        collection: None,
        project: "api".into(),
        role: "test".into(),
        body: "work".into(),
        name: None,
        sandbox: None,
    };
    core.prepare_peer(1, &intent, &digest(&intent).unwrap())
        .unwrap();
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
        files: Vec::new(),
        agent: None,
        ceiling: Sandbox::ReadOnly,
        change: Change::Spawn {
            one_shot: false,
            collection: None,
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
            Answer::Operation(Box::new(Reply::LiveRefusal {
                reason: Refusal::Unsupported,
            })),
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

#[test]
fn live_permits_bind_the_attempt_and_turn_but_allow_redirect_after_finish() {
    use crate::runtime::{
        branching::{AttemptedTurn, FinishedTurn},
        domain::ProviderTurnStatus,
    };
    let (_root, core) = owner();
    let agent = || core.store().agent(LOCAL).unwrap();
    let mut a = agent();
    a.last_attempted_turn = Some(AttemptedTurn {
        execution: "e".into(),
        thread: "t".into(),
        message: "initial".into(),
    });
    core.store().save(&a).unwrap();
    let live = |mode| {
        let mut intent = interrupt(&core);
        let Change::Control { target, .. } = intent.change else {
            unreachable!()
        };
        intent.change = Change::Live {
            target,
            mode,
            body: "go".into(),
        };
        intent
    };
    let redirect = live(DeliveryMode::Redirect);
    let steer = live(DeliveryMode::Steer);
    let rt = prepare(&core, &redirect);
    let mut st = prepare(&core, &steer);
    st.id.serial += 1;
    let mut a = agent();
    a.name = Some("renamed".into());
    core.store().save(&a).unwrap();
    assert!(core.prepare_dispatch(1, &st, steer.clone()).is_ok());
    a.turn_id = None;
    a.last_finished_turn = Some(FinishedTurn {
        execution: "e".into(),
        thread: "t".into(),
        turn: "first".into(),
        message: Some("initial".into()),
        outcome: ProviderTurnStatus::Completed,
        at: 10,
    });
    core.store().save(&a).unwrap();
    let missed = core.prepare_dispatch(1, &st, steer).err().unwrap();
    assert_eq!(missed.code(), "stale_turn");
    let scope = Scope::read(core.store().distributed()).unwrap();
    scope.seal(&st, Refusal::from_error(&missed)).unwrap();
    assert!(matches!(
        scope.seal(&st, Refusal::Stale).unwrap(),
        Decision::Refused {
            reason: Refusal::StaleTurn
        }
    ));
    assert!(core.prepare_dispatch(1, &rt, redirect.clone()).is_ok());
    let idle = prepare(&core, &redirect);
    a.last_attempted_turn.as_mut().unwrap().message = "new".into();
    core.store().save(&a).unwrap();
    for token in [rt, idle] {
        assert!(core.prepare_dispatch(1, &token, redirect.clone()).is_err());
    }
}

#[test]
fn pre_mesh_catalog_reports_unsupported_only_for_live_prepare() {
    let (_root, core) = owner();
    let mut agent = core.store().agent(LOCAL).unwrap();
    agent.tool_catalog = crate::compatibility::AgentCatalog::V2;
    core.store().save(&agent).unwrap();
    let mut intent = interrupt(&core);
    let control = Operation::Prepare {
        digest: digest(&intent).unwrap(),
        intent: intent.descriptor(),
    };
    let Change::Control { target, .. } = intent.change else {
        unreachable!()
    };
    intent.change = Change::Live {
        target,
        mode: DeliveryMode::Redirect,
        body: "change".into(),
    };
    let digest = digest(&intent).unwrap();
    let op = Operation::Prepare {
        digest: digest.clone(),
        intent: intent.descriptor(),
    };
    for (request, code) in [
        (&op, "unsupported_operation"),
        (&control, "invalid_request"),
    ] {
        let reply = core.prepare_peer(1, &intent.descriptor(), &digest).unwrap();
        assert!(matches!(
            reply,
            Reply::LiveRefusal {
                reason: Refusal::Unsupported
            }
        ));
        let error =
            received::answer(request, Some(Answer::Operation(Box::new(reply)))).unwrap_err();
        assert_eq!(error.code(), code);
    }
}

#[test]
fn selector_refusals_match_the_operation_and_owner_configuration() {
    let (_root, core) = owner();
    let mut intent = interrupt(&core);
    let Change::Control { target, .. } = intent.change.clone() else {
        panic!()
    };
    let prepare = |intent: &Intent| Operation::Prepare {
        digest: digest(intent).unwrap(),
        intent: intent.clone(),
    };
    let refusal_code = |op: &Operation, selector| {
        received::answer(
            op,
            Some(Answer::Operation(Box::new(Reply::SelectorRefused {
                selector,
            }))),
        )
        .unwrap_err()
        .code()
    };
    for op in [prepare(&intent), Operation::Status { target }] {
        for (selector, expected) in [
            (Selector::UnknownAgent, "unknown_agent"),
            (Selector::PurgedAgent, "agent_purged"),
            (Selector::Unsupported, "unsupported_operation"),
            (Selector::Role, denied().code()),
        ] {
            assert_eq!(refusal_code(&op, selector), expected);
        }
    }
    intent.change = Change::Spawn {
        one_shot: false,
        collection: None,
        project: "api".into(),
        role: "writer".into(),
        body: "work".into(),
        name: None,
        sandbox: None,
    };
    let reply = core
        .prepare_peer(1, &intent, &digest(&intent).unwrap())
        .unwrap();
    assert!(matches!(
        reply,
        Reply::SelectorRefused {
            selector: Selector::DefaultSandbox
        }
    ));
    let op = prepare(&intent);
    assert_eq!(
        refusal_code(&op, Selector::DefaultSandbox),
        "config_invalid"
    );
    assert_eq!(refusal_code(&op, Selector::Role), "invalid_value");
    assert_eq!(refusal_code(&op, Selector::Sandbox), denied().code());
    assert_eq!(refusal_code(&op, Selector::UnknownAgent), denied().code());
}
