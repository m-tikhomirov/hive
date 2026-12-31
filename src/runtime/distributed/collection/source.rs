use super::*;
impl Scope<'_> {
    pub(in crate::runtime::distributed) fn retain(
        &self,
        core: &Core,
        key: &Id,
        message: &str,
        task: bool,
    ) -> Result<()> {
        let peer = key.issuer;
        let key = key.to_string();
        let closed = self
            .db
            .query_row(
                "SELECT closed FROM dh_sources WHERE peer=?1 AND key=?2",
                params![peer, key],
                |r| r.get::<_, bool>(0),
            )
            .optional()
            .runtime()?;
        if closed == Some(true) {
            return Ok(());
        }
        let join = core
            .store()
            .create_join("human", &uuid::Uuid::new_v4().to_string(), None)?;
        core.store().join_member(
            &join,
            "human",
            MemberInput {
                message,
                position: 0,
                task_scoped: task,
            },
        )?;
        self.db
            .execute(
                "INSERT INTO dh_sources(peer,key,retained) VALUES(?1,?2,?3)",
                params![peer, key, join],
            )
            .runtime()?;
        Ok(())
    }
    fn source(
        &self,
        q: &Queries,
        peer: i64,
        key: &Id,
        part: Option<(bool, u64)>,
    ) -> Result<Answer> {
        self.collection_key(peer, key)?;
        let join: Option<String> = self
            .db
            .query_row(
                "SELECT retained FROM dh_sources WHERE peer=?1 AND key=?2 AND closed=0",
                params![peer, key.to_string()],
                |r| r.get(0),
            )
            .optional()
            .runtime()?;
        let Some(join) = join else {
            return Ok(Answer::Unavailable);
        };
        let mut snapshot = q.join_snapshot(&join)?;
        let mut member = snapshot.members.pop().ok_or_else(invalid)?;
        if !snapshot.closed() || member.outcome == JoinOutcome::Pending {
            return Ok(Answer::Collection {
                key: key.clone(),
                member: None,
            });
        }
        if let Some((completed, offset)) = part {
            let output = if completed {
                member.task_completed
            } else {
                member.output
            }
            .ok_or_else(denied)?;
            let target = output.read_target.ok_or_else(denied)?;
            let id = ReadTarget::parse(&target).artifact().ok_or_else(invalid)?;
            let mut page = q.output(id, offset, 65536)?;
            // An incomplete UTF-8 suffix can consume the rest of a damaged file.
            // Waiting for more bytes cannot repair a sealed result.
            if !page.eof && page.next_offset == offset && page.text.is_empty() {
                tracing::warn!(name:"federation.invalid_result",phase="decode",peer_slot=peer,decision="partial");
                return Ok(Answer::ArtifactUnavailable);
            }
            page.artifact_id = self.qualified(id, "f")?;
            return Ok(Answer::Output(page));
        }
        member.target = self.qualified(&member.target, "a")?;
        member.message_id = self.qualified(&member.message_id, "m")?;
        for output in [&mut member.output, &mut member.task_completed]
            .into_iter()
            .flatten()
        {
            if let Some(target) = &mut output.read_target {
                let id = ReadTarget::parse(target).artifact().ok_or_else(invalid)?;
                *target = format!("artifact:{}", self.qualified(id, "f")?);
            }
        }
        Ok(Answer::Collection {
            key: key.clone(),
            member: Some(Box::new(member)),
        })
    }
    fn collection_key(&self, peer: i64, key: &Id) -> Result<()> {
        if !matches!(key.kind, Kind::Message | Kind::Operation)
            || !self.member(peer)?
            || peer == self.slot
        {
            return Err(denied());
        }
        self.verify(key, peer, key.kind)
    }
    fn release(&self, peer: i64, key: Id) -> Result<Answer> {
        self.collection_key(peer, &key)?;
        self.db
            .execute(
                "INSERT INTO dh_sources(peer,key,closed) VALUES(?1,?2,1)
            ON CONFLICT(key) DO UPDATE SET closed=1 WHERE peer=?1 AND closed=0",
                params![peer, key.to_string()],
            )
            .runtime()?;
        Ok(Answer::Released { key })
    }
}
impl Shared {
    pub(in crate::runtime::distributed) async fn answer_collection(
        &self,
        peer: i64,
        lookup: Lookup,
    ) -> Result<Answer> {
        if let Lookup::Release { key } = lookup {
            return self
                .with(move |core| {
                    core.atomic(|core| Scope::read(core.store().distributed())?.release(peer, key))
                })
                .await;
        }
        self.peer_reader()?
            .directory(move |q| {
                let scope = Scope::read(q.distributed())?;
                match lookup {
                    Lookup::Collection { key } => scope.source(q, peer, &key, None),
                    Lookup::Overflow {
                        key,
                        completed,
                        offset,
                    } => scope.source(q, peer, &key, Some((completed, offset))),
                    _ => Err(denied()),
                }
            })
            .await
    }
}
