//! Directory snapshots are cut from one SQLite read, paged on the stream,
//! and visible to readers only after the last page commits. Each authenticated
//! link owns its sequence space. Reconnect replaces it with a fresh snapshot.
use super::{
    Deserialize, Result, Serialize,
    authority::Roster,
    denied,
    id::{Id, Kind},
    invalid,
};
use crate::sqlite::RuntimeResult as _;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeMap;

const LIMIT: u16 = 1024;
const MAX_VISIBLE: usize = LIMIT as usize;
const PAGE: usize = 64;
pub(crate) const FRESH: i64 = 15;
pub(crate) const TTL: i64 = 300;

pub(super) fn reconcile(db: &Connection, roster: &Roster, local: i64) -> Result<()> {
    // A higher signed revision invalidates every unconfirmed old projection.
    db.execute(
        "DELETE FROM dh_directory WHERE owner IN (SELECT slot FROM dh_peers WHERE revision<>?1)",
        [roster.revision],
    )
    .runtime()?;
    db.execute("DELETE FROM dh_peers WHERE revision<>?1", [roster.revision])
        .runtime()?;
    for m in &roster.members {
        db.execute("INSERT INTO dh_streams(peer,retired) VALUES(?1,?2) ON CONFLICT(peer) DO UPDATE SET retired=max(retired,excluded.retired)",params![m.slot,m.retired]).runtime()?;
        if m.retired {
            retire_stream(db, m.slot)?;
            continue;
        }
        db.execute(
            "INSERT INTO dh_peers(slot,alias,operator,revision) VALUES(?1,?2,?3,?4)
          ON CONFLICT(slot) DO UPDATE SET alias=excluded.alias,operator=excluded.operator",
            params![m.slot, m.alias, m.operator, roster.revision],
        )
        .runtime()?;
    }
    db.execute(
        "DELETE FROM dh_exports WHERE audience=?1 OR audience NOT IN(SELECT slot FROM dh_peers)",
        [local],
    )
    .runtime()?;
    Ok(())
}

pub(crate) fn agent_id(db: &Connection, local: &str) -> Result<Id> {
    db.query_row(
        "SELECT federation,slot,serial FROM dh_node n JOIN dh_ids b ON b.issuer=n.slot
        WHERE b.kind='a' AND b.local=?1",
        [local],
        |r| {
            Ok(Id {
                federation: r.get(0)?,
                issuer: r.get(1)?,
                kind: Kind::Agent,
                serial: r.get(2)?,
            })
        },
    )
    .optional()
    .runtime()?
    .ok_or_else(invalid)
}
pub(crate) fn retire_stream(db: &Connection, peer: i64) -> Result<()> {
    // A terminal report proves admission even if its receipt was lost.
    db.execute("UPDATE dh_outbox SET state=CASE WHEN outcome IS NOT NULL THEN 'accepted' WHEN attempted=0 THEN 'undeliverable' ELSE 'uncertain' END,body=NULL WHERE peer=?1 AND state='queued_remote'", [peer]).runtime()?;
    db.execute("DELETE FROM dh_outcomes WHERE peer=?1", [peer])
        .runtime()?;
    Ok(())
}
pub(crate) fn export(db: &Connection, agent: &str, peer: i64, withdraw: bool) -> Result<()> {
    let id: Id = agent.parse()?;
    if id.kind != Kind::Agent {
        return Err(invalid());
    }
    let local: String = db
        .query_row(
            "SELECT local FROM dh_ids b,dh_node n WHERE n.federation=?1 AND n.slot=?2
        AND b.issuer=n.slot AND b.serial=?3 AND b.kind='a'",
            params![id.federation, id.issuer, id.serial],
            |r| r.get(0),
        )
        .optional()
        .runtime()?
        .ok_or_else(denied)?;
    let changed = if withdraw {
        // Withdrawing and regranting before reconnect must not release old input.
        db.execute(
            "UPDATE dh_outbox SET skip=1 WHERE peer=?1 AND sender=?2 AND state='queued_remote'",
            params![peer, local],
        )
        .runtime()?;
        db.execute(
            "DELETE FROM dh_exports WHERE audience=?1 AND agent=?2",
            params![peer, local],
        )
        .runtime()?
    } else {
        let ok=db.query_row("SELECT EXISTS(SELECT 1 FROM agents WHERE id=?1 AND ended_at IS NULL AND json_extract(data,'$.tool_catalog')=3)
           AND ((SELECT count(*) FROM dh_exports WHERE audience=?2)<?3 OR EXISTS(SELECT 1 FROM dh_exports WHERE audience=?2 AND agent=?1))",
           params![local,peer,LIMIT],|r|r.get::<_,bool>(0)).runtime()?;
        if !ok {
            return Err(denied());
        }
        db.execute(
            "INSERT INTO dh_exports(audience,agent) VALUES(?1,?2) ON CONFLICT DO NOTHING",
            params![peer, local],
        )
        .runtime()?
    };
    if changed != 0 {
        db.execute("UPDATE dh_peers SET policy=policy+1 WHERE slot=?1", [peer])
            .runtime()?;
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Summary {
    #[serde(deserialize_with = "serde::Deserialize::deserialize")]
    pub approval: Option<Id>,
    #[serde(deserialize_with = "serde::Deserialize::deserialize")]
    pub name: Option<String>,
    #[serde(deserialize_with = "serde::Deserialize::deserialize")]
    pub role: Option<String>,
    pub state: String,
}
impl Summary {
    fn check(&self) -> Result<()> {
        if !matches!(
            self.state.as_str(),
            "starting" | "idle" | "running" | "stopping" | "stopped" | "failed"
        ) || self
            .name
            .iter()
            .chain(self.role.iter())
            .any(|s| s.len() > 1024 || s.chars().any(char::is_control))
        {
            return Err(invalid());
        }
        Ok(())
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    id: Id,
    #[serde(deserialize_with = "hive_input::decode::optional_object")]
    value: Option<Summary>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Page {
    policy: i64,
    sequence: u64,
    offset: usize,
    last: bool,
    #[serde(deserialize_with = "hive_input::decode::objects")]
    changes: Vec<Change>,
}
impl Page {
    pub(crate) fn snapshot_start(&self) -> Option<i64> {
        (self.sequence == 1 && self.offset == 0).then_some(self.policy)
    }
}

// The first validated page may be the last one received. A new policy
// invalidates the entire old cut even if the replacement never completes.
pub(crate) fn begin_snapshot(db: &Connection, peer: i64, policy: i64) -> Result<()> {
    let previous = db
        .query_row(
            "SELECT inbound_policy FROM dh_peers WHERE slot=?1",
            [peer],
            |r| r.get::<_, i64>(0),
        )
        .runtime()?;
    if policy < previous {
        return Err(denied());
    }
    if policy > previous {
        db.execute("DELETE FROM dh_directory WHERE owner=?1", [peer])
            .runtime()?;
        db.execute(
            "UPDATE dh_peers SET inbound_policy=?2,connected=0,seen=NULL WHERE slot=?1",
            params![peer, policy],
        )
        .runtime()?;
    }
    Ok(())
}
pub(crate) type Projection = BTreeMap<i64, Summary>;
pub(crate) fn projection(db: &Connection, peer: i64) -> Result<(i64, Projection)> {
    let policy = db
        .query_row("SELECT policy FROM dh_peers WHERE slot=?1", [peer], |r| {
            r.get(0)
        })
        .optional()
        .runtime()?
        .ok_or_else(denied)?;
    let mut stmt=db.prepare_cached("SELECT b.serial,json_extract(a.data,'$.name'),json_extract(a.data,'$.role'),a.state
        FROM dh_exports x JOIN agents a ON a.id=x.agent JOIN dh_ids b ON b.kind='a' AND b.local=x.agent
        WHERE x.audience=?1 AND a.ended_at IS NULL AND json_extract(a.data,'$.tool_catalog')=3 LIMIT ?2").runtime()?;
    let rows = stmt
        .query_map(params![peer, LIMIT + 1], |r| {
            Ok((
                r.get(0)?,
                Summary {
                    approval: None,
                    name: r.get(1)?,
                    role: r.get(2)?,
                    state: r.get(3)?,
                },
            ))
        })
        .runtime()?
        .collect::<rusqlite::Result<Projection>>()
        .runtime()?;
    if rows.len() > MAX_VISIBLE {
        return Err(denied());
    }
    for row in rows.values() {
        row.check()?;
    }
    Ok((policy, rows))
}

#[derive(Default)]
pub(crate) struct Publisher {
    policy: i64,
    sequence: u64,
    sent: Projection,
}
impl Publisher {
    pub fn pages(
        &mut self,
        network: &str,
        slot: i64,
        policy: i64,
        visible: Projection,
    ) -> Result<Vec<Page>> {
        if self.policy != policy {
            self.policy = policy;
            self.sequence = 0;
            self.sent.clear();
        }
        let mut changes: BTreeMap<i64, Option<Summary>> = self
            .sent
            .keys()
            .filter(|k| !visible.contains_key(k))
            .map(|&k| (k, None))
            .collect();
        changes.extend(
            visible
                .iter()
                .filter(|(k, v)| self.sent.get(*k) != Some(*v))
                .map(|(k, v)| (*k, Some(v.clone()))),
        );
        if !changes.is_empty() || self.sequence == 0 {
            self.sequence = self.sequence.checked_add(1).ok_or_else(invalid)?;
            self.sent = visible;
        }
        let mut iter = changes.into_iter().peekable();
        let mut pages = Vec::new();
        loop {
            let changes = iter
                .by_ref()
                .take(PAGE)
                .map(|(serial, value)| Change {
                    id: Id {
                        federation: network.to_owned(),
                        issuer: slot,
                        kind: Kind::Agent,
                        serial,
                    },
                    value,
                })
                .collect();
            let last = iter.peek().is_none();
            pages.push(Page {
                policy,
                sequence: self.sequence,
                offset: pages.len() * PAGE,
                last,
                changes,
            });
            if last {
                return Ok(pages);
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Receiver {
    policy: i64,
    sequence: u64,
    pending: Vec<Change>,
    next_policy: i64,
}
pub(crate) struct Cut {
    reset: bool,
    policy: i64,
    changes: Vec<Change>,
}
impl Receiver {
    pub fn accept(&mut self, network: &str, peer: i64, page: Page) -> Result<Option<Cut>> {
        let reset = page.policy > self.policy;
        let empty = page.changes.is_empty();
        let next = if reset {
            1
        } else if empty {
            self.sequence
        } else {
            self.sequence.checked_add(1).ok_or_else(invalid)?
        };
        if page.policy <= 0
            || page.policy < self.policy
            || page.sequence != next
            || page.sequence == 0
            || page.offset != self.pending.len()
            || page.changes.len() > PAGE
            || (!page.last && page.changes.len() != PAGE)
            || (empty && page.offset != 0)
            || (page.offset != 0 && page.policy != self.next_policy)
            || page.offset + page.changes.len() > MAX_VISIBLE * 2
        {
            return Err(denied());
        }
        self.next_policy = page.policy;
        for change in page.changes {
            let id = &change.id;
            if id.kind != Kind::Agent
                || id.issuer != peer
                || id.federation != network
                || self
                    .pending
                    .last()
                    .is_some_and(|c| c.id.serial >= id.serial)
                || (reset && change.value.is_none())
            {
                return Err(denied());
            }
            if let Some(value) = &change.value {
                value.check()?;
                if value.approval.as_ref().is_some_and(|a| {
                    a.issuer != peer || a.federation != network || a.kind != Kind::Approval
                }) {
                    return Err(denied());
                }
            }
            self.pending.push(change);
        }
        if !page.last {
            return Ok(None);
        }
        self.policy = page.policy;
        self.sequence = page.sequence;
        Ok(Some(Cut {
            reset,
            policy: page.policy,
            changes: std::mem::take(&mut self.pending),
        }))
    }
}
impl Cut {
    pub(crate) fn changed(&self) -> bool {
        self.reset || !self.changes.is_empty()
    }
    pub(crate) fn install(self, db: &Connection, peer: i64) -> Result<()> {
        if self.reset {
            begin_snapshot(db, peer, self.policy)?;
            db.execute("DELETE FROM dh_directory WHERE owner=?1", [peer])
                .runtime()?;
        }
        for change in self.changes {
            let serial = change.id.serial;
            if let Some(v) = change.value {
                db.prepare_cached("INSERT INTO dh_directory(owner,serial,name,role,state,approval) VALUES(?1,?2,?3,?4,?5,?6)
                   ON CONFLICT(owner,serial) DO UPDATE SET name=excluded.name,role=excluded.role,state=excluded.state,approval=excluded.approval").runtime()?
                   .execute(params![peer,serial,v.name,v.role,v.state,v.approval.map(|id|id.serial)]).runtime()?;
            } else {
                db.execute(
                    "DELETE FROM dh_directory WHERE owner=?1 AND serial=?2",
                    params![peer, serial],
                )
                .runtime()?;
            }
        }
        // Only a complete cut proves a grant loss. A partially transferred
        // snapshot temporarily invalidates discovery, never queued delivery.
        db.execute("UPDATE dh_outbox SET skip=1 WHERE state='queued_remote' AND peer=?1 AND skip=0
            AND NOT EXISTS(SELECT 1 FROM dh_directory WHERE owner=?1 AND serial=dh_outbox.recipient)",[peer]).runtime()?;
        let count = db
            .query_row(
                "SELECT count(*) FROM dh_directory WHERE owner=?1",
                [peer],
                |r| r.get::<_, i64>(0),
            )
            .runtime()?;
        if count > i64::from(LIMIT) {
            return Err(denied());
        }
        if db
            .execute(
                "UPDATE dh_peers SET seen=?1,connected=1 WHERE slot=?2",
                params![
                    i64::try_from(crate::state::now()).map_err(|e| invalid().with_source(e))?,
                    peer
                ],
            )
            .runtime()?
            != 1
        {
            return Err(denied());
        }
        Ok(())
    }
}
