use super::*;
use crate::runtime::{provider::WorkerTransport, test_support::RuntimeFixture};
use std::sync::atomic::Ordering;

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "One poisoned registry drives each shutdown path"
)]
async fn poisoned_registry_cannot_strand_admission_or_idle_waits_or_spin_interruption() {
    let fixture = RuntimeFixture::new();
    let (agent, shutdown) = fixture
        .hub
        .with(|core| Ok((core.store().agent("agent")?, core.shutdown().clone())))
        .await
        .unwrap();
    let mut transport = WorkerTransport::new(&fixture, serde_json::json!({}));
    transport.use_claude_callbacks();
    let incoming = transport.hold_incoming();
    let turns = Arc::new(Semaphore::new(1));
    let _held = turns.clone().acquire_owned().await.unwrap();
    let notify = Notify::new();
    let mut permit = None;
    let mut hub = fixture.hub.clone();
    hub.local_slot = Some(1);
    hub.enrolled = true;
    let db = crate::runtime::open_for_enrollment(&fixture.temp.path().join("mesh.sqlite")).unwrap();
    db.execute("INSERT INTO dh_node VALUES(1,'11112222333344445555666677778888',1,'a','b',0,1,NULL,0,1000)",[]).unwrap();
    db.execute(
        "INSERT INTO dh_peers(slot,alias,operator,revision) VALUES(1,'alpha',0,1),(2,'beta',0,1)",
        [],
    )
    .unwrap();
    let reader = crate::runtime::reader::Reader::start(
        crate::runtime::store::Queries::open_read_only(&fixture.temp.path().join("mesh.sqlite"))
            .unwrap(),
        hub.published.clone(),
        Arc::default(),
        Arc::default(),
        hub.wake.clone(),
    );
    assert!(hub.reader.set(reader.reader.downgrade()).is_ok());
    {
        let mut driver = SessionLoop {
            applied_turn_selection: agent.desired_selection(),
            selection: agent.desired_selection(),
            relaunch: false,
            execution: ExecutionHandle::new(&hub, "agent", "execution"),
            state: SessionState::from(&agent),
            rpc: &mut transport.session,
            shutdown: &shutdown,
            notify: &notify,
            turns: &turns,
            permit: &mut permit,
            idle_seconds: 0,
            thread_id: "thread",
            idle_at: Instant::now(),
            stop_deadline: None,
            interrupt_sent: false,
            admission: None,
            active: None,
            native_permission: None,
            pending_steering: vec![],
            pending_tools: vec![],
        };
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                fixture.hub.wake.poison_agents_for_test();
            }))
            .is_err()
        );
        shutdown.store(true, Ordering::Release);
        fixture.hub.wake.all();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), driver.await_admission())
                .await
                .unwrap()
                .unwrap()
        );
        tokio::time::timeout(Duration::from_millis(100), driver.wait_for_event(false))
            .await
            .unwrap()
            .unwrap();
        driver.active = Some(ActiveTurn {
            message: Message {
                header: None,
                has_attachments: false,
                attachments: vec![],
                joined: false,
                id: "message".into(),
                sender: "human".into(),
                recipient: "agent".into(),
                body: "body".into(),
                state: MessageState::Submitting,
            },
            turn_id: "turn".into(),
            started: Instant::now(),
        });
        driver.stop_deadline = Some(Instant::now() + Duration::from_secs(10));
        assert!(
            tokio::time::timeout(Duration::from_millis(20), driver.wait_for_event(true))
                .await
                .is_err()
        );
        // An outstanding remote spawn must return control to the loop
        // before contacting the peer, and retire with its native turn.
        let spawn = IncomingFrame::parse(
            serde_json::json!({"id":11,"method":"item/tool/call","params":{
                "threadId":"thread","turnId":"turn","tool":"hive_spawn","callId":"spawn-1",
                "arguments":{"node":"beta","project":"api","role":"worker","body":"work"}
            }}),
        );
        driver.handle_frame(spawn).await.unwrap();
        assert_eq!(driver.pending_tools.len(), 1);
        for (id, name, target) in [
            (12, "hive_status", "dh1.remote"),
            (13, "hive_read", "dh1.remote"),
            (14, "hive_read", "artifact:dh1.remote"),
            (15, "hive_terminate", "dh1.remote"),
            (16, "hive_status", "dh1.remote"),
            (17, "hive_status", "dh1.remote"),
            (18, "hive_status", "dh1.remote"),
        ] {
            let frame = IncomingFrame::parse(
                serde_json::json!({"id":id,"method":"item/tool/call","params":{
                    "threadId":"thread","turnId":"turn","tool":name,"callId":format!("call-{id}"),
                    "arguments":{"target":target}
                }}),
            );
            driver.handle_frame(frame).await.unwrap();
        }
        assert_eq!(driver.pending_tools.len(), 8);
        for name in ["hive_status", "hive_terminate"] {
            let local = IncomingFrame::parse(
                serde_json::json!({"id":19,"method":"item/tool/call","params":{
                    "threadId":"thread","turnId":"turn","tool":name,"callId":"local",
                    "arguments":{"target":"dh1.11112222333344445555666677778888.1.a.7"}
                }}),
            );
            assert!(!driver.start_tool(&local).await.unwrap());
        }

        let listing = |id, node| {
            IncomingFrame::parse(
                serde_json::json!({"id":id,"method":"item/tool/call","params":{
                    "threadId":"thread","turnId":"turn","tool":"hive_agents","callId":format!("call-{id}"),
                    "arguments":{"node":node}
                }}),
            )
        };
        assert!(!driver.start_tool(&listing(21, "alpha")).await.unwrap());
        assert!(driver.start_tool(&listing(22, "beta")).await.unwrap());
        assert_eq!(driver.pending_tools.len(), 8);

        driver.interrupt_sent = true;
        let retired = IncomingFrame::parse(
            serde_json::json!({"id":20,"method":"item/tool/call","params":{
                "threadId":"thread","turnId":"turn","tool":"hive_status","callId":"retired",
                "arguments":{"target":"dh1.11112222333344445555666677778888.1.a.7"}
            }}),
        );
        driver.handle_frame(retired).await.unwrap();
        driver.abandon_tools().await.unwrap();
        assert!(driver.pending_tools.is_empty());
    }
    drop(reader.reader);
    reader.thread.join().unwrap().unwrap();
    let mut calls = transport.callback_log();
    assert!(calls.remove(0).to_string().contains("agent_busy"));
    assert_eq!(calls[0], serde_json::json!({"forgotten":20}));
    assert_eq!(calls.len(), 9);
    assert!(calls.iter().all(|c| c["forgotten"].is_number()));
    drop(hub);
    assert!(permit.is_none());
    drop(incoming);
    transport.finish().await;
    fixture.finish();
}
