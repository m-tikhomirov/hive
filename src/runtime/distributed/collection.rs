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
    Retry,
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

impl Shared {
    // One pump per authenticated link. Requests use the same bounded RPC
    // slots as interactive reads. Dropping the link leaves durable work.
    pub(crate) async fn collect_from(&self, peer: i64) -> std::convert::Infallible {
        let mut after = String::new();
        loop {
            tokio::time::sleep(Duration::from_millis(300)).await;
            if let Err(error) = self.collect_page(peer, &mut after).await {
                tracing::warn!(name:"federation.collection_retry",peer_slot=peer,phase="collect",
                    code=error.code(),error=&error as &(dyn std::error::Error+'static),decision="retry");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
    async fn collect_page(&self, peer: i64, after: &mut String) -> Result<()> {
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
                "close" => self.release_collection(work).await?,
                "seal" => self.recover_operation(peer, work.key).await?,
                "collect" => self.collect_member(work).await?,
                _ => return Err(invalid()),
            }
        }
        Ok(())
    }

    async fn release_collection(&self, work: Work) -> Result<()> {
        if matches!(self.probe(work.peer,Lookup::Release{key:work.key.clone()}).await,
             Some(Answer::Released{key}) if key==work.key)
        {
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
            .await?;
        }
        Ok(())
    }

    async fn collect_member(&self, work: Work) -> Result<()> {
        let Some(Answer::Collection {
            key,
            member: Some(mut member),
        }) = self
            .probe(
                work.peer,
                Lookup::Collection {
                    key: work.key.clone(),
                },
            )
            .await
        else {
            return Ok(());
        };
        if key != work.key || member.outcome == JoinOutcome::Pending {
            return Err(denied());
        }
        for (completed, entry) in [
            (false, &mut member.output),
            (true, &mut member.task_completed),
        ] {
            if let Some(output) = entry
                && output.read_target.is_some()
            {
                let text = match self.copy_overflow(&work, completed, &output.text).await? {
                    Overflow::Retry => return Ok(()),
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
    async fn copy_overflow(&self, work: &Work, completed: bool, preview: &str) -> Result<Overflow> {
        #[derive(serde::Deserialize)]
        struct Text {
            text: String,
        }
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
                _ => return Ok(Overflow::Retry),
            };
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
        let value = match serde_json::from_str::<Text>(&encoded) {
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
