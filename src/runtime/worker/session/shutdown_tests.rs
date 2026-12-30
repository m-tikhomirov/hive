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
    let incoming = transport.hold_incoming();
    let turns = Arc::new(Semaphore::new(1));
    let _held = turns.clone().acquire_owned().await.unwrap();
    let notify = Notify::new();
    let mut permit = None;
    {
        let mut driver = SessionLoop {
            applied_turn_selection: agent.desired_selection(),
            selection: agent.desired_selection(),
            relaunch: false,
            execution: ExecutionHandle::new(&fixture.hub, "agent", "execution"),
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
        driver.abandon_tools().await.unwrap();
        assert!(driver.pending_tools.is_empty());
    }
    assert!(permit.is_none());
    drop(incoming);
    transport.finish().await;
    fixture.finish();
}
