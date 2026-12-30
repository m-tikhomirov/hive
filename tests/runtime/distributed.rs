//! A real private two-daemon mesh. Both provider executables are the runtime mocks.
use super::*;
use std::net::TcpListener;

fn ctl(f: &Harness, args: &[&str]) -> Value {
    let mut command = support::command(cli_binary());
    let result = command
        .arg("--state-dir")
        .arg(&f.root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}: {} {}",
        args[0],
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

fn pair() -> (Harness, Harness) {
    let a = Harness::new();
    let b = Harness::new();
    let home = a.tmp.path().canonicalize().unwrap();
    let ledger = home.join("authority");
    let ledger = ledger.to_str().unwrap();
    let roster = home.join("roster.json");
    let roster = roster.to_str().unwrap();
    let key = ctl(&a, &["federation", "init", "--authority", ledger]);
    let addresses = [
        TcpListener::bind("127.0.0.1:0").unwrap(),
        TcpListener::bind("127.0.0.1:0").unwrap(),
    ];
    for (i, (f, alias)) in [(&a, "alpha"), (&b, "beta")].into_iter().enumerate() {
        let dir = f.tmp.path().canonicalize().unwrap().join("identity");
        let cert = ctl(
            f,
            &["federation", "keygen", "--identity", dir.to_str().unwrap()],
        );
        ctl(
            &a,
            &[
                "federation",
                "admit",
                "--authority",
                ledger,
                "--certificate",
                cert["certificate"].as_str().unwrap(),
                "--alias",
                alias,
                "--address",
                &addresses[i].local_addr().unwrap().to_string(),
            ],
        );
    }
    ctl(
        &a,
        &[
            "federation",
            "roster",
            "--authority",
            ledger,
            "--out",
            roster,
        ],
    );
    for f in [&a, &b] {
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
    (a, b)
}

fn export(f: &mut Harness, to: &str) -> String {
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
    ctl(f, &["federation", "export", "--agent", &id, "--to", to]);
    id
}

fn see(f: &Harness, alias: &str, id: &str) {
    support::wait::wait_until(
        support::wait::TEST_TIMEOUT,
        support::wait::POLL_INTERVAL,
        "visible peer",
        || {
            let rows = f.ok(json!({"op":"agents","node":alias}));
            (rows["agents"][0]["id"] == id && rows["agents"][0]["online"] == true).then_some(())
        },
    );
    let status = ctl(f, &["status", id]);
    assert_eq!(status["agent"]["id"], id);
    assert_eq!(status["agent"]["node"], alias);
    assert_eq!(status["remote"], true);
    assert!(status["agent"].get("cwd").is_none());
}

#[test]
fn two_owners_agree_on_addresses_and_replace_disconnected_exports() {
    let (mut a, mut b) = pair();
    let first = export(&mut a, "beta");
    let second = export(&mut b, "alpha");
    a.start();
    b.start();
    see(&a, "beta", &second);
    see(&b, "alpha", &first);
    assert_eq!(
        ctl(&a, &["agents", "--limit", "1"])["next_directory_after"],
        first
    );
    assert_eq!(
        ctl(&a, &["agents", "--directory-after", &first])["agents"][0]["id"],
        second
    );
    b.shutdown();
    ctl(
        &b,
        &[
            "federation",
            "export",
            "--agent",
            &second,
            "--to",
            "alpha",
            "--withdraw",
        ],
    );
    b.start();
    see(&b, "alpha", &first);
    support::wait::wait_until(
        support::wait::TEST_TIMEOUT,
        support::wait::POLL_INTERVAL,
        "withdrawn on resnapshot",
        || {
            let rows = a.ok(json!({"op":"agents","node":"beta"}));
            (rows["agents"] == json!([])).then_some(())
        },
    );
    assert!(
        a.call(json!({"op":"status","target":second}))
            .get("error")
            .is_some()
    );
    b.shutdown();
    a.shutdown();
}
