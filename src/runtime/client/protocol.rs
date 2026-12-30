//! Negotiate only on read-only exchanges. Once a mutation has a wire version,
//! every retry uses that version and its original durable identity.
use super::{api, envelope};
use crate::{
    compatibility::{CONTROL_PROTOCOL, CONTROL_RANGE},
    error::{Error, Result},
};
use serde::Deserialize;
use serde_json::Value;

pub(super) const PROBE_ID: &str = "hive-control-protocol-probe";
pub(super) const LEGACY: u32 = 1;

/// This exact pre-dispatch error was shipped in 0.1.0. Operation-level
/// incompatibility, invalid JSON and uncertain transport are never fallbacks.
pub(super) fn legacy_refusal(reply: &Value) -> bool {
    reply
        == &serde_json::json!({"error":{
            "code":"incompatible_protocol",
            "message":"Unsupported control protocol. Hive 0.1.0 supports 1 through 1; update the CLI or daemon to a compatible build."
        }})
}

pub(super) fn fallback(reply: &Value) -> Option<u32> {
    if legacy_refusal(reply) {
        return Some(LEGACY);
    }
    for version in ["0.2.0", "0.2.1"] {
        if reply
            == &serde_json::json!({"error":{
                "code":"incompatible_protocol",
                "message":format!("Unsupported control protocol. Hive {version} supports 1 through 2; update the CLI or daemon to a compatible build.")
            }})
        {
            return Some(2);
        }
    }
    None
}
pub(super) fn pinned() -> Result<Option<u32>> {
    match std::env::var_os("HIVE_CONTROL_PROTOCOL").as_deref() {
        None => Ok(None),
        Some(value) if value == "1" => Ok(Some(LEGACY)),
        Some(value) if value == "2" => Ok(Some(2)),
        Some(value) if value == "3" => Ok(Some(CONTROL_PROTOCOL)),
        Some(_) => Err(Error::incompatible_protocol(
            "HIVE_CONTROL_PROTOCOL must select a supported Hive control protocol (1, 2 or 3).",
        )),
    }
}

pub(super) fn read_only(request: &api::Request) -> bool {
    request.is_read_only() || matches!(request, api::Request::Live(_) | api::Request::Usage(_))
}

pub(super) enum Selection {
    Use(u32),
    Refused(Value),
}

pub(super) fn selected(reply: Value, attempted: u32) -> Result<Selection> {
    #[derive(Deserialize)]
    struct Peer {
        binary_sha256: String,
        protocols: hive_input::compatibility::ProtocolRange,
        #[serde(deserialize_with = "crate::decode::object")]
        provider_selection: crate::runtime::ProviderSelection,
        status: String,
    }
    if envelope::error(&reply, envelope::Policy::Observation)?.is_some() {
        return Ok(Selection::Refused(reply));
    }
    let peer: Peer =
        serde_json::from_value(reply).map_err(|cause| envelope::invalid().with_source(cause))?;
    if peer.status != "running"
        || (attempted == LEGACY) != peer.provider_selection.antigravity.is_none()
        || !peer.protocols.contains(attempted)
        || !CONTROL_RANGE.contains(attempted)
        || ![
            &peer.binary_sha256,
            &peer.provider_selection.codex,
            &peer.provider_selection.claude,
        ]
        .into_iter()
        .chain(peer.provider_selection.antigravity.iter())
        .all(|hash| {
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
    {
        return Err(envelope::invalid());
    }
    Ok(Selection::Use(attempted))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::client::{Client, socket_path};
    use serde_json::json;
    use std::{
        io::{BufRead, BufReader, Write},
        os::unix::net::UnixListener,
        thread,
        time::Duration,
    };

    fn legacy_error() -> Value {
        json!({"error":{"code":"incompatible_protocol","message":
            "Unsupported control protocol. Hive 0.1.0 supports 1 through 1; update the CLI or daemon to a compatible build."}})
    }

    fn ping(version: u32) -> Value {
        let hash = "a".repeat(64);
        let mut selection = json!({"codex":hash,"claude":hash});
        if version != LEGACY {
            selection["antigravity"] = json!(hash);
        }
        json!({"status":"running", "protocols":{"minimum":1,"maximum":version},
             "binary_sha256": hash,"provider_selection":selection})
    }

    fn serve(replies: Vec<Option<Value>>, exercise: impl FnOnce(Client<'_>)) -> Vec<Value> {
        let root = tempfile::tempdir_in("/tmp").unwrap();
        std::fs::create_dir(root.path().join("runtime")).unwrap();
        let listener = UnixListener::bind(socket_path(root.path())).unwrap();
        listener.set_nonblocking(true).unwrap();
        thread::scope(|scope| {
            let server = scope.spawn(move || {
                let mut reads = Vec::new();
                for reply in replies {
                    let mut socket = crate::test_support::wait_until(
                        Duration::from_secs(5),
                        Duration::from_millis(1),
                        || match listener.accept() {
                            Ok((socket, _)) => Some(socket),
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => None,
                            Err(e) => panic!("negotiation test accept: {e}"),
                        },
                    );
                    socket.set_nonblocking(false).unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut line = String::new();
                    BufReader::new(&socket).read_line(&mut line).unwrap();
                    reads.push(serde_json::from_str(&line).unwrap());
                    if let Some(reply) = reply {
                        writeln!(socket, "{reply}").unwrap();
                    }
                }
                reads
            });
            exercise(Client::new(root.path()));
            server.join().unwrap()
        })
    }

    #[test]
    fn released_peer_is_selected_before_a_mutation_in_both_clients() {
        for asynchronous in [false, true] {
            let requests = serve(
                vec![
                    Some(legacy_error()),
                    Some(ping(1)),
                    Some(json!({"ok":true})),
                ],
                |client| {
                    let raw = json!({"op":"send","target":"agent","body":"once"});
                    if asynchronous {
                        let args = serde_json::from_value(raw).unwrap();
                        let rt = crate::calls::executor().unwrap();
                        let result: Value = rt
                            .block_on(client.observe(
                                "mutation",
                                &args,
                                tokio::time::Instant::now() + Duration::from_secs(5),
                            ))
                            .unwrap();
                        assert_eq!(result, json!({"ok":true}));
                    } else {
                        assert_eq!(client.request("mutation", raw).unwrap(), json!({"ok":true}));
                    }
                },
            );
            let trace: Vec<_> = requests
                .iter()
                .map(|r| (&r["protocol"], &r["args"]["op"]))
                .collect();
            assert_eq!(
                serde_json::to_value(trace).unwrap(),
                json!([[3, "ping"], [1, "ping"], [1, "send"]])
            );
            assert_eq!(requests[2]["id"], "mutation");
        }
    }

    #[test]
    fn remote_mutations_never_reach_negotiated_older_daemons() {
        let remote = json!({"op":"spawn","node":"beta","project":"api","role":"reviewer","cwd":"/tmp","request_id":"k","body":"review"});
        for raw in [remote.clone(), json!({"op":"batch","operations":[remote]})] {
            for (version, refusal) in [
                (1, legacy_error()),
                (
                    2,
                    json!({"error":{"code":"incompatible_protocol","message":
                "Unsupported control protocol. Hive 0.2.1 supports 1 through 2; update the CLI or daemon to a compatible build."}}),
                ),
            ] {
                let requests = serve(vec![Some(refusal), Some(ping(version))], |client| {
                    assert_eq!(
                        client.request("mutation", &raw).unwrap_err().code(),
                        "incompatible_protocol"
                    );
                });
                assert!(requests.iter().all(|v| v["args"]["op"] == "ping"));
            }
        }
    }

    #[test]
    fn directory_arguments_are_never_downgraded() {
        for raw in [
            json!({"op":"agents","node":"beta"}),
            json!({"op":"agents","directory_after":"cursor"}),
        ] {
            let args = serde_json::from_value(raw.clone()).unwrap();
            for version in [1, 2] {
                assert!(super::super::admit_request(version, &args).is_err());
            }
            let refused = json!({"error":{"code":"incompatible_protocol","message":
                "Unsupported control protocol. Hive 0.2.1 supports 1 through 2; update the CLI or daemon to a compatible build."}});
            for asynchronous in [true, false] {
                let requests = serve(vec![Some(refused.clone())], |client| {
                    if asynchronous {
                        let rt = crate::calls::executor().unwrap();
                        assert!(
                            rt.block_on(client.observe::<Value>(
                                "list",
                                &args,
                                tokio::time::Instant::now() + Duration::from_secs(5)
                            ))
                            .is_err()
                        );
                    } else {
                        assert!(client.request("list", &raw).is_err());
                    }
                });
                assert_eq!(requests.len(), 1);
                assert_eq!(requests[0]["protocol"], 3);
            }
        }
    }
    #[test]
    fn released_v2_uses_its_own_probe_and_sends_once() {
        for version in ["0.2.0", "0.2.1"] {
            let refused = json!({"error":{"code":"incompatible_protocol","message":format!(
                "Unsupported control protocol. Hive {version} supports 1 through 2; update the CLI or daemon to a compatible build.")}});
            let requests = serve(
                vec![Some(refused), Some(ping(2)), Some(json!({"ok":true}))],
                |client| {
                    assert_eq!(
                        client
                            .request("mutation", json!({"op":"terminate","target":"agent"}))
                            .unwrap(),
                        json!({"ok":true})
                    );
                },
            );
            assert_eq!(requests[0]["protocol"], 3);
            assert_eq!(requests[1]["protocol"], 2);
            assert_eq!(requests[1]["args"]["op"], "ping");
            assert_eq!(requests[2]["protocol"], 2);
            assert_eq!(requests[2]["args"]["op"], "terminate");
        }
    }
    #[test]
    fn inconclusive_or_unrepresentable_probe_cannot_submit_a_mutation() {
        for response in [
            None,
            Some(json!({})),
            Some(
                json!({"error":{"code":"incompatible_protocol","message":"Cannot represent this page."}}),
            ),
        ] {
            let requests = serve(vec![response], |client| {
                let reply = client.request("mutation", json!({"op":"terminate","target":"agent"}));
                assert!(reply.is_err() || reply.unwrap().get("error").is_some());
            });
            assert_eq!(requests[0]["args"]["op"], "ping");
        }
    }

    #[test]
    fn a_lost_mutation_response_does_not_switch_protocols() {
        let requests = serve(vec![Some(ping(3)), None], |client| {
            assert!(
                client
                    .request("mutation", json!({"op":"terminate","target":"agent"}))
                    .is_err()
            );
        });
        assert_eq!(requests[1]["protocol"], 3);
        assert_eq!(requests[1]["args"]["op"], "terminate");
    }
}
