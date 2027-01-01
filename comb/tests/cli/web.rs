//! `comb web` over plain HTTP, with a root that no service has open.
use super::*;
use comb::{
    Actor, Comb,
    store::{AppendEvidence, Consolidate, Write as Entry},
};
use serde_json::json;
use std::{
    io::{BufRead, BufReader, Read},
    net::{TcpListener, TcpStream},
    process::Child,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

struct Web {
    child: Child,
    port: u16,
    key: String,
}

impl Web {
    fn start(root: &Path) -> TestResult<Self> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_comb"))
            .arg("--root")
            .arg(root)
            .args(["web", "--port", "0", "--no-open"])
            .env_remove("COMB_LOG")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut printed = String::new();
        let output = child.stdout.take().ok_or("child stdout was not piped")?;
        BufReader::new(output).read_line(&mut printed)?;
        let (_, link) = printed
            .trim()
            .split_once("http://127.0.0.1:")
            .ok_or("no link was printed")?;
        let (port, key) = link.split_once("/#key=").ok_or("the link has no key")?;
        Ok(Self {
            port: port.parse()?,
            key: key.into(),
            child,
        })
    }

    fn post(&self, path: &str, key: &str, body: &Value) -> TestResult<(u16, Value)> {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port))?;
        stream.set_read_timeout(Some(Duration::from_secs(30)))?;
        let body = body.to_string();
        write!(
            stream,
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\
             Authorization: Bearer {key}\r\nContent-Length: {}\r\n\r\n{body}",
            self.port,
            body.len()
        )?;
        let mut reply = String::new();
        stream.read_to_string(&mut reply)?;
        let (head, body) = reply.split_once("\r\n\r\n").ok_or("no reply")?;
        let status = head.split(' ').nth(1).ok_or("no status")?.parse()?;
        Ok((status, serde_json::from_str(body)?))
    }

    fn ask(&self, question: &Value) -> TestResult<(u16, Value)> {
        self.post("/api/questions", &self.key, question)
    }

    fn command(&self, id: &str, command: &Value) -> TestResult<(u16, Value)> {
        let write = json!({"id": id, "command": command});
        self.post("/api/commands", &self.key, &write)
    }
}

impl Web {
    /// End the page, and return what it wrote to the terminal besides its link.
    fn finish(mut self) -> TestResult<String> {
        self.child.kill()?;
        let mut written = String::new();
        let mut output = self.child.stderr.take().ok_or("stderr was not piped")?;
        output.read_to_string(&mut written)?;
        Ok(written)
    }
}

impl Drop for Web {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

const PROPOSAL: &str = "---\ntitle: Merge\ntype: proposal\n---\n\nThey say the same.\n";

#[test]
fn a_page_without_a_service_reads_and_decides() -> TestResult<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("orchard");
    drop(comb::Comb::init(&root)?);
    cli(&root, &["put", "review/merge"], Some(PROPOSAL), true)?;
    let web = Web::start(&root)?;

    let (status, pages) = web.ask(&json!({"op": "pages"}))?;
    assert_eq!((status, &pages[0]["slug"]), (200, &json!("review/merge")));
    assert_eq!(pages[0]["waits"], true);
    let hash = pages[0]["hash"].clone();
    let decide = |hash: &Value| {
        json!({"op": "decide", "slug": "review/merge", "hash": hash,
            "decision": "accept", "reason": "One is enough."})
    };
    let id = "5f0c6f2e-6a52-4c7e-9a53-0d6f3c5f9f10";
    let (status, done) = web.command(id, &decide(&hash))?;
    assert_eq!(status, 200, "{done}");
    // Repeating it is no second decision, and the old text can no longer be decided.
    assert_eq!(web.command(id, &decide(&hash))?.1["replayed"], true);
    let other = "5f0c6f2e-6a52-4c7e-9a53-0d6f3c5f9f11";
    let (status, refused) = web.command(other, &decide(&hash))?;
    assert_eq!(
        (status, &refused["error"]["code"]),
        (409, &json!("conflict"))
    );

    let (_, page) = web.ask(&json!({"op": "page", "slug": "review/merge"}))?;
    let metadata = &page["page"]["metadata"];
    assert_eq!(metadata["decision"]["reason"], "One is enough.");
    assert_eq!(page["page"]["timeline"].as_array().map(Vec::len), Some(1));
    assert!(!web.waits("review/merge")?);
    Ok(())
}

/// Somebody other than a person, writing between two questions of the page.
struct Curator<'a> {
    root: &'a Path,
    actor: Actor,
}

impl<'a> Curator<'a> {
    fn new(root: &'a Path) -> Self {
        let actor = Actor::Agent {
            bridge: "hive".into(),
            id: "agent-1".into(),
            role: Some("curator".into()),
            execution: "execution-1".into(),
            turn: "turn-1".into(),
        };
        Self { root, actor }
    }

    fn append(&self, id: &str, slug: &str) -> TestResult<()> {
        let evidence = AppendEvidence {
            text: "The window is 12 hours.",
            source: "retry.rs",
            compiled: None,
            expected: None,
        };
        let write = Entry::new(&self.actor, &id.parse()?, None)?;
        Comb::open(self.root)?.append(&slug.parse()?, evidence, &write)?;
        Ok(())
    }

    fn capture(&self) -> TestResult<String> {
        let write = Entry::new(&self.actor, &"capture".parse()?, None)?;
        let note = Comb::open(self.root)?.capture("The index is old.", &write)?;
        Ok(note.slug.to_string())
    }

    fn consolidate(&self, note: &str, target: &str) -> TestResult<()> {
        let mut comb = Comb::open(self.root)?;
        let (note, target) = (note.parse()?, target.parse()?);
        let request = Consolidate {
            note_hash: comb.get(&note)?.hash,
            target_hash: comb.get(&target)?.hash,
            note,
            target,
            summary: "The index is old. [evidence:new]".into(),
            recopy: false,
        };
        let write = Entry::new(&self.actor, &"consolidate".parse()?, Some("run-1"))?;
        comb.consolidate(&request, &write)?;
        Ok(())
    }
}

impl Web {
    /// The list once every page in it has been read.
    fn pages(&self) -> TestResult<Vec<Value>> {
        loop {
            let (status, pages) = self.ask(&json!({"op": "pages"}))?;
            assert_eq!(status, 200, "{pages}");
            let pages = pages.as_array().ok_or("no list")?.clone();
            if pages.iter().all(|page| page["known"] == true) {
                return Ok(pages);
            }
        }
    }

    /// Whether this page waits for a person, which its entry in the list has to agree with.
    fn waits(&self, slug: &str) -> TestResult<bool> {
        let (_, page) = self.ask(&json!({"op": "page", "slug": slug}))?;
        let pages = self.pages()?;
        let listed = pages
            .iter()
            .find(|page| page["slug"] == slug)
            .ok_or("the page is not listed")?;
        assert_eq!(listed["waits"], page["waits"], "{page}");
        assert_eq!(listed["reviewed"], page["reviewed"], "{page}");
        Ok(page["waits"] == true)
    }
}

const PAYMENTS: &str = "---\ntitle: Payments\ntype: component\n---\n\nIt charges.\n";

#[test]
fn evidence_of_an_agent_waits_although_the_summary_is_reviewed() -> TestResult<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("orchard");
    drop(Comb::init(&root)?);
    let slug = "components/payments";
    cli(&root, &["put", slug], Some(PAYMENTS), true)?;
    let web = Web::start(&root)?;
    assert!(!web.waits(slug)?);

    Curator::new(&root).append("first", slug)?;
    assert!(web.waits(slug)?);
    let (_, page) = web.ask(&json!({"op": "page", "slug": slug}))?;
    let added = &page["page"]["timeline"][0]["metadata"]["id"];
    assert!(added.is_string(), "{page}");
    assert_eq!(
        (&page["unverified"], &page["reviewed"]),
        (&json!(false), &json!(false))
    );
    assert_eq!(page["unreviewed"], json!([added]));

    let review = json!({"op": "review", "slug": slug, "hash": page["hash"]});
    let (status, done) = web.command("5f0c6f2e-6a52-4c7e-9a53-0d6f3c5f9f12", &review)?;
    assert_eq!(status, 200, "{done}");
    assert!(!web.waits(slug)?);
    let (_, page) = web.ask(&json!({"op": "page", "slug": slug}))?;
    assert_eq!(
        (&page["reviewed"], &page["unreviewed"]),
        (&json!(true), &json!([]))
    );
    Ok(())
}

#[test]
fn a_note_waits_again_once_it_says_more_than_was_consolidated() -> TestResult<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("orchard");
    drop(Comb::init(&root)?);
    cli(&root, &["put", "components/search"], Some(PAYMENTS), true)?;
    let curator = Curator::new(&root);
    let note = curator.capture()?;
    let web = Web::start(&root)?;
    assert!(web.waits(&note)?);
    curator.consolidate(&note, "components/search")?;
    assert!(!web.waits(&note)?);
    assert!(web.waits("components/search")?);
    curator.append("later", &note)?;
    assert!(web.waits(&note)?);
    Ok(())
}

#[test]
fn a_page_that_comb_cannot_read_waits_too() -> TestResult<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("orchard");
    drop(Comb::init(&root)?);
    for slug in ["components/broken", "components/gone", "components/whole"] {
        cli(&root, &["put", slug], Some(PAYMENTS), true)?;
    }
    std::fs::write(root.join("components/broken.md"), "No title.")?;
    std::fs::remove_file(root.join("components/gone.md"))?;
    let listed: Vec<_> = Web::start(&root)?
        .pages()?
        .iter()
        .map(|page| json!([page["slug"], page["reviewed"], page["waits"]]))
        .collect();
    assert_eq!(
        listed,
        [
            json!(["components/broken", false, true]),
            json!(["components/whole", true, false])
        ]
    );
    Ok(())
}

#[test]
fn links_continue_after_the_last_one() -> TestResult<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("orchard");
    drop(Comb::init(&root)?);
    for (slug, text) in [
        ("concepts/a", "[[concepts/c]]"),
        ("concepts/b", "[[concepts/c]]"),
    ] {
        let page = format!("---\ntitle: One\ntype: concept\n---\n\nSee {text}.\n");
        cli(&root, &["put", slug], Some(&page), true)?;
    }
    let web = Web::start(&root)?;
    let links = |after: Option<&str>| -> TestResult<Vec<Value>> {
        let question =
            json!({"op": "links", "slug": "concepts/c", "incoming": true, "after": after});
        let (_, reply) = web.ask(&question)?;
        let references = reply["references"].as_array().ok_or("no links")?;
        Ok(references.iter().map(|each| each["slug"].clone()).collect())
    };
    assert_eq!(links(None)?, ["concepts/a", "concepts/b"]);
    assert_eq!(links(Some("concepts/a"))?, ["concepts/b"]);
    Ok(())
}

#[test]
fn what_waits_is_known_for_any_number_of_pages() -> TestResult<()> {
    let temp = tempfile::tempdir()?;
    let (root, drafts) = (temp.path().join("orchard"), temp.path().join("drafts"));
    drop(Comb::init(&root)?);
    std::fs::create_dir(&drafts)?;
    for number in 0..1_100 {
        std::fs::write(drafts.join(format!("p{number:04}.md")), PROPOSAL)?;
    }
    // An import takes at most a thousand pages.
    let later = temp.path().join("later");
    std::fs::create_dir(&later)?;
    for number in 1_000..1_100 {
        let name = format!("p{number:04}.md");
        std::fs::rename(drafts.join(&name), later.join(&name))?;
    }
    for directory in [&drafts, &later] {
        let path = directory.to_str().ok_or("the path is not UTF-8")?;
        cli(&root, &["import", path, "--prefix", "review"], None, true)?;
    }
    let last = "review/p1099";
    let decide = [
        "decide",
        last,
        "accept",
        "--reason",
        "Same.",
        "--expected-hash",
    ];
    let hash = cli(&root, &["get", last], None, true)?["hash"].clone();
    let hash = hash.as_str().ok_or("no hash")?;
    cli(&root, &[&decide[..], &[hash]].concat(), None, true)?;

    let web = Web::start(&root)?;
    let pages = web.pages()?;
    assert_eq!(pages.len(), 1_100);
    let settled: Vec<_> = pages.iter().filter(|page| page["waits"] == false).collect();
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0]["slug"], last);
    Ok(())
}

#[test]
fn commands_work_beside_a_busy_page_and_it_stays_quiet() -> TestResult<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("orchard");
    drop(comb::Comb::init(&root)?);
    cli(&root, &["put", "review/merge"], Some(PROPOSAL), true)?;
    let web = Web::start(&root)?;
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| -> TestResult<()> {
        // As while the page opens with a long queue: one request after the other.
        let asking: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    let mut refused = Vec::new();
                    while !done.load(Ordering::Relaxed) {
                        let question = json!({"op": "page", "slug": "review/merge"});
                        match web.ask(&question) {
                            Ok((200, _)) => {}
                            other => refused.push(format!("{other:?}")),
                        }
                    }
                    refused
                })
            })
            .collect();
        let commands =
            (0..25).try_for_each(|_| cli(&root, &["get", "review/merge"], None, true).map(drop));
        done.store(true, Ordering::Relaxed);
        for each in asking {
            let refused = each.join().map_err(|_| "a request panicked")?;
            assert_eq!(refused, Vec::<String>::new());
        }
        commands
    })?;
    assert_eq!(web.finish()?, "");
    Ok(())
}

#[test]
fn only_known_questions_pass_and_only_with_the_key() -> TestResult<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("orchard");
    drop(comb::Comb::init(&root)?);
    let web = Web::start(&root)?;
    let pages = json!({"op": "pages"});
    assert_eq!(web.post("/api/questions", "wrong", &pages)?.0, 401);
    for question in [
        json!({"op": "credential_create"}),
        json!({"op": "pages", "limit": 5}),
        json!({"op": "page", "slug": "../escape"}),
    ] {
        let (status, refused) = web.ask(&question)?;
        assert!((400..500).contains(&status), "{question}: {status}");
        assert!(refused["error"]["message"].is_string(), "{refused}");
    }
    let (status, missing) = web.ask(&json!({"op": "page", "slug": "nowhere"}))?;
    assert_eq!(
        (status, &missing["error"]["code"]),
        (404, &json!("not_found"))
    );
    Ok(())
}

#[test]
fn a_taken_port_is_named() -> TestResult<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("orchard");
    drop(comb::Comb::init(&root)?);
    let taken = TcpListener::bind(("127.0.0.1", 0))?;
    let port = taken.local_addr()?.port().to_string();
    let output = Command::new(env!("CARGO_BIN_EXE_comb"))
        .arg("--root")
        .arg(&root)
        .args(["web", "--no-open", "--port", &port])
        .output()?;
    assert_eq!(output.status.code(), Some(2));
    let message = String::from_utf8(output.stderr)?;
    assert!(message.contains("--port"), "{message}");
    assert!(message.contains("free"), "{message}");
    Ok(())
}
