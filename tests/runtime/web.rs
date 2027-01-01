//! `hivectl web` over plain HTTP, against a daemon with the mock provider.
use super::*;
use std::{
    io::{BufRead, BufReader, Lines, Read, Write},
    net::TcpStream,
};

struct Web {
    child: support::ChildGuard,
    port: u16,
    key: String,
}

struct Reply {
    status: u16,
    headers: String,
    body: String,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| panic!("{}", self.body))
    }
}

impl Web {
    fn start(f: &Harness) -> Self {
        let mut child = support::ChildGuard::new(
            support::command(cli_binary())
                .arg("--state-dir")
                .arg(&f.root)
                .args(["web", "--port", "0", "--no-open"])
                .current_dir(f.tmp.path())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap(),
        );
        let mut printed = String::new();
        let output = child.stdout.as_mut().unwrap();
        BufReader::new(output).read_line(&mut printed).unwrap();
        let (_, link) = printed.trim().split_once("http://127.0.0.1:").unwrap();
        let (port, key) = link.split_once("/#key=").unwrap();
        Self {
            child,
            port: port.parse().unwrap(),
            key: key.into(),
        }
    }

    /// The raw exchange; `headers` ends every line with CRLF.
    fn exchange(&self, method: &str, path: &str, headers: &str, body: &str) -> TcpStream {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream
            .set_read_timeout(Some(support::wait::TEST_TIMEOUT))
            .unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{body}",
            body.len()
        )
        .unwrap();
        stream
    }

    fn reply(&self, method: &str, path: &str, headers: &str, body: &str) -> Reply {
        let mut text = String::new();
        self.exchange(method, path, headers, body)
            .read_to_string(&mut text)
            .unwrap();
        let (headers, body) = text.split_once("\r\n\r\n").unwrap();
        Reply {
            status: headers.split(' ').nth(1).unwrap().parse().unwrap(),
            headers: headers.to_lowercase(),
            body: body.into(),
        }
    }

    fn host(&self) -> String {
        format!("Host: 127.0.0.1:{}\r\n", self.port)
    }

    fn signed(&self) -> String {
        format!("{}Authorization: Bearer {}\r\n", self.host(), self.key)
    }

    fn get(&self, path: &str) -> Reply {
        self.reply("GET", path, &self.signed(), "")
    }

    fn command(&self, id: &str, command: &Value) -> Reply {
        let body = json!({"id": id, "command": command}).to_string();
        self.reply("POST", "/api/commands", &self.signed(), &body)
    }

    /// Follow the live stream; blank lines only keep it open.
    fn follow(&self, agent: Option<&str>) -> Frames {
        let query = agent.map_or_else(String::new, |agent| format!("?agent={agent}"));
        let path = format!("/api/events{query}");
        let stream = self.exchange("GET", &path, &self.signed(), "");
        Frames(BufReader::new(stream).lines())
    }
}

struct Frames(Lines<BufReader<TcpStream>>);

impl Frames {
    /// The next frame that satisfies the test; headers and chunk sizes are skipped.
    fn until(&mut self, what: &str, accept: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + support::wait::TEST_TIMEOUT;
        for line in &mut self.0 {
            assert!(Instant::now() < deadline, "no frame: {what}");
            let frame = serde_json::from_str::<Value>(&line.unwrap());
            if let Ok(frame) = frame
                && frame.is_object()
                && accept(&frame)
            {
                return frame;
            }
        }
        panic!("the stream ended before: {what}");
    }
}

#[test]
fn only_the_printed_link_opens_the_api() {
    let mut f = Harness::new();
    f.start();
    let web = Web::start(&f);

    let page = web.reply("GET", "/needs-you", &web.host(), "");
    assert_eq!(page.status, 200);
    assert!(page.body.starts_with("<!doctype html>"), "{}", page.body);
    for header in [
        "content-security-policy: default-src 'none'",
        "x-content-type-options: nosniff",
        "referrer-policy: no-referrer",
    ] {
        assert!(page.headers.contains(header), "{}", page.headers);
    }

    for path in ["/api/session", "/api/events", "/api/logins", "/api/nothing"] {
        let refused = web.reply("GET", path, &web.host(), "");
        assert_eq!(refused.status, 401, "{path}");
        assert_eq!(refused.json()["error"]["code"], "sign_in_required");
    }
    // Another site's name for this address is refused, key or not.
    let signed = web
        .signed()
        .replace("Host: 127.0.0.1", "Host: rebound.test");
    assert_eq!(web.reply("GET", "/api/session", &signed, "").status, 421);

    let wrong = web.reply("POST", "/api/session", &web.host(), r#"{"key":"wrong"}"#);
    assert_eq!(wrong.status, 401);
    let offered = json!({"key": web.key}).to_string();
    let accepted = web.reply("POST", "/api/session", &web.host(), &offered);
    assert_eq!(accepted.json()["key"], web.key.as_str());
    let session = web.get("/api/session").json();
    assert_eq!(session["version"], env!("CARGO_PKG_VERSION"));
}

#[test]
fn a_repeated_command_acts_once_and_its_result_is_streamed() {
    let mut f = Harness::new();
    f.start();
    let web = Web::start(&f);
    let mut workspace = web.follow(None);
    workspace.until("the empty workspace", |frame| frame["type"] == "workspace");

    let spawn = json!({"op": "spawn", "role": "implementor", "body": "reply: first",
        "cwd": f.tmp.path(), "name": "Hazel"});
    let id = Uuid::new_v4().to_string();
    let first = web.command(&id, &spawn).json();
    let agent = first["agent_id"].as_str().unwrap().to_owned();
    assert_eq!(web.command(&id, &spawn).json()["agent_id"], agent.as_str());
    assert_eq!(
        f.ok(json!({"op": "agents"}))["agents"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    workspace.until("the new agent", |frame| {
        frame.to_string().contains(&agent) && frame.to_string().contains("Hazel")
    });

    let mut conversation = web.follow(Some(&agent));
    conversation.until("the first answer", |frame| {
        frame.to_string().contains("turn_finished")
    });
    let send = json!({"op": "send", "target": agent, "body": "reply: second", "mode": "next-turn"});
    assert_eq!(web.command(&Uuid::new_v4().to_string(), &send).status, 200);
    conversation.until("the second message", |frame| {
        frame.to_string().contains("reply: second")
    });

    let history = web.get(&format!("/api/agents/{agent}/history?before=3"));
    let reply = history.json();
    let events = reply["events"]["events"].as_array().unwrap();
    assert!(!events.is_empty());
    assert!(
        events
            .iter()
            .all(|event| event["seq"].as_u64().unwrap() < 3)
    );
}

#[test]
fn every_login_comes_with_what_is_known_about_it() {
    let mut f = Harness::new();
    f.start();
    let id = f.spawn("reply: here");
    let web = Web::start(&f);
    web.follow(Some(&id)).until("the answer", |frame| {
        frame.to_string().contains("turn_finished")
    });
    let logins = web.get("/api/logins").json();
    let profiles = logins["profiles"].as_array().unwrap();
    assert!(!profiles.is_empty(), "{logins}");
    for profile in profiles {
        let records = profile["availability"].as_array().unwrap();
        assert!(!records.is_empty(), "{profile}");
        for record in records {
            assert!(record["state"].is_string(), "{record}");
            assert!(record["updated_at"].is_u64(), "{record}");
        }
    }
    assert!(logins["groups"].is_array() && logins["usage"].is_array());
}

#[test]
fn refusals_keep_their_status_and_nothing_else_passes() {
    let mut f = Harness::new();
    f.start();
    let web = Web::start(&f);
    let id = || Uuid::new_v4().to_string();
    let missing = Uuid::new_v4().to_string();

    let stop = web.command(&id(), &json!({"op": "stop", "target": missing}));
    assert!((400..500).contains(&stop.status), "{}", stop.status);
    assert!(stop.json()["error"]["message"].is_string());
    let shutdown = web.command(&id(), &json!({"op": "shutdown"}));
    assert_eq!(shutdown.json()["error"]["code"], "invalid_request");
    assert_eq!(
        web.get("/api/agents/..%2F..%2Fetc/history?before=1").status,
        404
    );
    assert_eq!(web.reply("PUT", "/", &web.signed(), "").status, 404);
    f.ok(json!({"op": "ping"}));
}

#[test]
fn the_page_outlives_the_daemon_and_ends_with_the_command() {
    let mut f = Harness::new();
    f.start();
    let id = f.spawn("reply: here");
    let mut web = Web::start(&f);
    let mut workspace = web.follow(None);
    workspace.until("the agent", |frame| frame.to_string().contains(&id));

    f.shutdown();
    workspace.until("the lost daemon", |frame| frame["connection"] == "lost");
    let send = json!({"op": "send", "target": id, "body": "x", "mode": "next-turn"});
    let refused = web.command(&Uuid::new_v4().to_string(), &send);
    assert!(refused.status >= 500, "{}", refused.status);
    assert_eq!(web.get("/").status, 200);

    f.start();
    workspace.until("the daemon again", |frame| {
        frame["connection"] == "live" && frame.to_string().contains(&id)
    });
    let process = rustix::process::Pid::from_child(&web.child);
    rustix::process::kill_process(process, rustix::process::Signal::INT).unwrap();
    assert!(web.child.wait().unwrap().success());
}
