//! Origin-owned collection. The worker keeps a native join until the origin
//! has its own copy, even if the original agent is purged meanwhile.
use super::*;
use crate::{
    federation::mail::{Answer, Lookup},
    runtime::{
        Core,
        api::joins::{JoinMember, JoinOutcome, JoinOutput, MEMBER_BYTES},
        domain::ReadTarget,
        store::{MemberInput, Queries},
    },
};
use std::time::Duration;
mod slots;
mod source;
pub(super) use slots::BatchSlot;

enum Overflow {
    Lost,
    Text(String),
}
struct Work {
    key: Id,
    peer: i64,
    phase: String,
}

impl Scope<'_> {
    fn collection_work(&self, peer: i64, after: &str) -> Result<Vec<Work>> {
        let mut query=self.db.prepare_cached("SELECT key,phase FROM dh_collect
            WHERE peer=?1 AND key>?2 AND phase<>'binding'
            UNION ALL SELECT id,'seal' FROM dh_operations WHERE peer=?1 AND id>?2 AND recovering=1 AND response IS NULL
            ORDER BY 1 LIMIT 8").runtime()?;
        let rows = query
            .query_map(params![peer, after], |r| {
                Ok((r.get::<_, String>(0)?, r.get(1)?))
            })
            .runtime()?;
        rows.map(|row| {
            let (key, phase) = row.runtime()?;
            Ok(Work {
                key: key.parse()?,
                peer,
                phase,
            })
        })
        .collect()
    }

    fn save_member(&self, core: &Core, work: &Work, member: &JoinMember) -> Result<()> {
        let key = work.key.to_string();
        let Some((join,requester,position,message,target))=self.db.query_row(
            "SELECT j.id,j.requester,c.position,m.message_id,m.target FROM dh_collect c
             JOIN joins j ON j.id=c.join_id JOIN join_members m ON m.join_id=c.join_id AND m.position=c.position
             WHERE c.peer=?1 AND c.key=?2 AND c.phase='collect' AND j.state IN ('collecting','deadline_passed')
             AND m.outcome='pending'",
            params![work.peer,key],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?))
        ).optional().runtime()? else{return Ok(())};
        if member.target != target || member.message_id != self.qualified(&message, "m")? {
            return Err(denied());
        }
        let preview = |output: &Option<JoinOutput>, budget| {
            output
                .as_ref()
                .map(|v| {
                    core.store()
                        .join_preview(&join, &requester, &v.text, budget)
                })
                .transpose()
        };
        let output = preview(&member.output, MEMBER_BYTES)?;
        let used = output.as_ref().map_or(0, |v| v.text.len());
        let completion = preview(&member.task_completed, MEMBER_BYTES.saturating_sub(used))?;
        self.db.execute("UPDATE join_members SET outcome=?3,output=?4,output_final=?5,task_selection=?6,task_completed=?7,reason=?8
            WHERE join_id=?1 AND position=?2",params![join,position,member.outcome,
            output.map(crate::api::json_text),member.output_selection==Some(crate::runtime::domain::OutputSelection::FinalAnswer),
            member.output_selection,completion.map(crate::api::json_text),member.reason]).runtime()?;
        self.db
            .execute("UPDATE dh_collect SET phase='close' WHERE key=?1", [key])
            .runtime()?;
        self.db
            .execute("UPDATE joins SET dirty=1 WHERE id=?1", [join])
            .runtime()?;
        Ok(())
    }
}

fn collection_error(reply: Option<Answer>) -> crate::error::Error {
    use crate::error::Error;
    match reply {
        Some(Answer::ReadFailed) => Error::remote_read_failed(
            "The owner could not read the requested data. Check the owner daemon logs.",
        ),
        None | Some(Answer::Unavailable) => {
            Error::daemon_unavailable("The remote owner is unavailable.")
        }
        _ => denied(),
    }
}

impl Shared {
    // One pump per authenticated link. Requests use the same bounded RPC
    // slots as interactive reads. Dropping the link leaves durable work.
    pub(crate) async fn collect_from(&self, peer: i64) -> std::convert::Infallible {
        let mut after = String::new();
        let mut attempts = crate::federation::Attempts::default();
        let mut failed = false;
        loop {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let mut phase = "scan";
            if let Err(error) = self.collect_page(peer, &mut after, &mut phase).await {
                failed = true;
                if attempts.report(phase, Some(&error)) {
                    tracing::warn!(name:"federation.collection_retry",peer_slot=peer,phase=phase,attempt=attempts.count,
                        code=error.code(),error=&error as &(dyn std::error::Error+'static),decision="retry");
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            } else if after.is_empty() {
                // Reset only after a whole sweep without an error.
                if !failed && attempts.count != 0 {
                    tracing::info!(name:"federation.collection_restored",peer_slot=peer,count=attempts.count);
                    attempts = crate::federation::Attempts::default();
                }
                failed = false;
            }
        }
    }
    async fn collect_page(
        &self,
        peer: i64,
        after: &mut String,
        phase: &mut &'static str,
    ) -> Result<()> {
        let cursor = after.clone();
        let jobs = self
            .peer_reader()?
            .directory(move |q| Scope::read(q.distributed())?.collection_work(peer, &cursor))
            .await?;
        if jobs.is_empty() {
            after.clear();
            return Ok(());
        }
        for work in jobs {
            *after = work.key.to_string();
            match work.phase.as_str() {
                "close" => {
                    *phase = "release";
                    self.release_collection(work).await?;
                }
                "seal" => {
                    *phase = "seal";
                    self.recover_operation(peer, work.key).await?;
                }
                "collect" => {
                    *phase = "collect";
                    self.collect_member(work, phase).await?;
                }
                _ => return Err(invalid()),
            }
        }
        Ok(())
    }

    async fn release_collection(&self, work: Work) -> Result<()> {
        let reply = self
            .probe(
                work.peer,
                Lookup::Release {
                    key: work.key.clone(),
                },
            )
            .await;
        if !matches!(&reply,Some(Answer::Released{key}) if *key==work.key) {
            return Err(collection_error(reply));
        }
        self.with(move |core| {
            core.store()
                .distributed()
                .execute(
                    "DELETE FROM dh_collect WHERE key=?1 AND phase='close'",
                    [work.key.to_string()],
                )
                .runtime()?;
            Ok(())
        })
        .await
    }

    async fn collect_member(&self, work: Work, phase: &mut &'static str) -> Result<()> {
        let reply = self
            .probe(
                work.peer,
                Lookup::Collection {
                    key: work.key.clone(),
                },
            )
            .await;
        let mut member = match reply {
            // A queued letter may not have reached the owner yet.
            Some(Answer::Unavailable) => return Ok(()),
            Some(Answer::Collection { key, member }) if key == work.key => {
                let Some(member) = member else { return Ok(()) };
                member
            }
            other => return Err(collection_error(other)),
        };
        if member.outcome == JoinOutcome::Pending {
            return Err(denied());
        }
        for (completed, entry) in [
            (false, &mut member.output),
            (true, &mut member.task_completed),
        ] {
            if let Some(output) = entry
                && let Some(target) = &output.read_target
            {
                *phase = "overflow";
                let copied = self
                    .copy_overflow(&work, completed, &output.text, target)
                    .await?;
                *phase = "collect";
                let text = match copied {
                    Overflow::Lost => {
                        // Preserve what the worker could prove, without advertising
                        // a broken owner path or presenting a preview as complete.
                        output.read_target = None;
                        member.reason = Some("artifact_unavailable".into());
                        member.outcome = JoinOutcome::Failed;
                        continue;
                    }
                    Overflow::Text(t) => t,
                };
                *output = JoinOutput {
                    text,
                    read_target: None,
                };
            }
        }
        self.with(move |core| {
            core.atomic(|core| {
                Scope::read(core.store().distributed())?.save_member(core, &work, &member)
            })
        })
        .await
    }
    async fn copy_overflow(
        &self,
        work: &Work,
        completed: bool,
        preview: &str,
        target: &str,
    ) -> Result<Overflow> {
        let mut encoded = String::new();
        let mut offset = 0;
        let mut binding = None;
        loop {
            let page = match self
                .probe(
                    work.peer,
                    Lookup::Overflow {
                        key: work.key.clone(),
                        completed,
                        offset,
                    },
                )
                .await
            {
                Some(Answer::Output(page)) => page,
                Some(Answer::ArtifactUnavailable) => return Ok(Overflow::Lost),
                other => return Err(collection_error(other)),
            };
            if !matches_artifact(&work.key, work.peer, target, &page.artifact_id) {
                tracing::warn!(name:"federation.invalid_result",phase="binding",peer_slot=work.peer,decision="partial");
                return Ok(Overflow::Lost);
            }
            if page.offset != offset
                || page.next_offset <= offset
                || page.text.len() > 65536
                || page.next_offset - offset
                    != u64::try_from(page.text.len()).map_err(|e| invalid().with_source(e))?
                || page.next_offset > page.bytes
                || page.eof != (page.next_offset == page.bytes)
                || page.bytes > crate::limits::JOIN_TRANSPORT_BYTES as u64
                || binding
                    .as_ref()
                    .is_some_and(|b| b != &(page.artifact_id.clone(), page.bytes))
            {
                return Err(denied());
            }
            binding = Some((page.artifact_id, page.bytes));
            encoded.push_str(&page.text);
            if page.eof {
                break;
            }
            offset = page.next_offset;
        }
        let value = match hive_input::decode::from_slice::<Text>(encoded.as_bytes()) {
            Ok(v) if v.text.starts_with(preview) => v,
            Ok(_) => {
                tracing::warn!(name:"federation.invalid_result",phase="preview",peer_slot=work.peer,decision="partial");
                return Ok(Overflow::Lost);
            }
            Err(e) => {
                tracing::warn!(name:"federation.invalid_result",phase="decode",peer_slot=work.peer,decision="partial",
                    error=&e as &(dyn std::error::Error+'static));
                return Ok(Overflow::Lost);
            }
        };
        Ok(Overflow::Text(value.text))
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Text {
    text: String,
}
fn matches_artifact(key: &Id, peer: i64, target: &str, artifact: &str) -> bool {
    target.strip_prefix("artifact:") == Some(artifact)
        && artifact.parse::<Id>().is_ok_and(|id| {
            id.kind == Kind::Artifact && id.issuer == peer && id.federation == key.federation
        })
}

#[test]
fn overflow_requires_the_announced_file_and_named_text() {
    let key: Id = format!("dh1.{}.1.o.1", "a".repeat(32)).parse().unwrap();
    let file = format!("dh1.{}.2.f.1", key.federation);
    let target = format!("artifact:{file}");
    assert!(matches_artifact(&key, 2, &target, &file));
    assert!(!matches_artifact(
        &key,
        2,
        &target,
        &file.replace(".f.1", ".f.2")
    ));
    assert!(!matches_artifact(&key, 1, &target, &file));
    for raw in [
        r#"["text"]"#,
        r#"{"text":"ok","extra":0}"#,
        r#"{"text":"a","text":"b"}"#,
    ] {
        assert!(hive_input::decode::from_slice::<Text>(raw.as_bytes()).is_err());
    }
}
