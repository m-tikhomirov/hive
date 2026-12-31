//! Capabilities change when the owner restarts. Exchange a bounded inventory
//! once per authenticated connection and retain it through disconnections.
use super::*;
use serde_json::{Value, json};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Inventory {
    projects: BTreeMap<String, Project>,
    operations: Vec<String>,
    #[serde(deserialize_with = "hive_input::decode::objects")]
    pub combs: Vec<Store>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    roles: Vec<String>,
    sandbox: crate::config::Sandbox,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Store {
    pub id: Id,
    pub name: String,
    pub binding: String,
}
const PROJECT_BYTES: usize = 32 * 1024;
fn projects(policy: &crate::federation::operations::Policy) -> BTreeMap<String, Project> {
    policy
        .projects
        .iter()
        .map(|(name, p)| {
            (
                name.clone(),
                Project {
                    roles: p.roles.clone(),
                    sandbox: p.sandbox,
                },
            )
        })
        .collect()
}
pub(crate) fn check_projects(policy: &crate::federation::operations::Policy) -> Result<()> {
    if crate::runtime::api::encoded_len(&projects(policy)) > PROJECT_BYTES {
        return Err(crate::error::Error::config_invalid(
            "The distributed.projects directory exceeds 32 KiB. Reduce project names or role lists.",
        ));
    }
    Ok(())
}
impl Inventory {
    pub(crate) fn publish(
        db: &Connection,
        policy: &crate::federation::operations::Policy,
    ) -> Result<Self> {
        let (slot, operator) = db
            .query_row("SELECT slot,operator FROM dh_node", [], |r| {
                Ok((r.get(0)?, r.get::<_, bool>(1)?))
            })
            .runtime()?;
        let mut data = Self {
            projects: BTreeMap::new(),
            operations: vec![],
            combs: vec![],
        };
        if !operator {
            data.operations = [
                "agents",
                "status",
                "read",
                "send",
                "attachments",
                "approvals",
                "control",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect();
            data.projects = projects(policy);
            if !data.projects.is_empty() {
                data.operations.push("spawn".into());
            }
        }
        if cfg!(feature = "comb") {
            let mut stmt = db
                .prepare("SELECT id,store,name FROM dh_knowledge_roots WHERE retired=0 ORDER BY id")
                .runtime()?;
            for row in stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })
                .runtime()?
            {
                let (id, binding, name) = row.runtime()?;
                let binding =
                    serde_json::from_str(&binding).map_err(|e| invalid().with_source(e))?;
                let id: Id = id.parse()?;
                data.combs.push(Store { id, name, binding });
            }
            if !data.combs.is_empty() {
                data.operations.push("comb".into());
            }
        }
        data.install(db, slot)?;
        Ok(data)
    }
    pub(crate) fn install(&self, db: &Connection, slot: i64) -> Result<()> {
        let network: String = db
            .query_row("SELECT federation FROM dh_node", [], |r| r.get(0))
            .runtime()?;
        let mut seen = std::collections::HashSet::new();
        let encoded = serde_json::to_string(self).map_err(|e| invalid().with_source(e))?;
        if encoded.len() > PROJECT_BYTES + 4096
            || self.combs.iter().any(|s| {
                !crate::federation::id::valid_alias(&s.name)
                    || uuid::Uuid::parse_str(&s.binding).is_err()
                    || s.id.kind != Kind::Comb
                    || s.id.issuer != slot
                    || s.id.federation != network
                    || !seen.insert(&s.id)
            })
        {
            return Err(invalid());
        }
        if db
            .execute(
                "UPDATE dh_peers SET inventory=?2 WHERE slot=?1",
                params![slot, encoded],
            )
            .runtime()?
            != 1
        {
            return Err(denied());
        }
        Ok(())
    }
    fn decode(raw: &str) -> Result<Self> {
        serde_json::from_str(raw).map_err(|e| invalid().with_source(e))
    }
}
#[cfg(feature = "comb")]
pub(crate) fn discovered(db: &Connection) -> Result<Vec<(i64, Inventory)>> {
    let mut stmt = db
        .prepare_cached(
            "SELECT slot,inventory FROM dh_peers WHERE inventory IS NOT NULL ORDER BY slot",
        )
        .runtime()?;
    stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .runtime()?
        .map(|row| {
            let (slot, raw) = row.runtime()?;
            Ok((slot, Inventory::decode(&raw)?))
        })
        .collect()
}
pub(crate) fn members(db: &Connection, paused: bool) -> Result<Vec<Value>> {
    let now = crate::convert::capped_i64(crate::state::now());
    let mut stmt=db.prepare_cached("SELECT p.slot,p.alias,p.operator,p.seen,p.connected,p.inventory,p.slot=n.slot FROM dh_peers p CROSS JOIN dh_node n WHERE p.revision=n.revision ORDER BY p.slot").runtime()?;
    stmt.query_map([],|r| {
        let local=r.get::<_,bool>(6)?;
        let seen=r.get::<_,Option<i64>>(3)?;
        let online=!paused && r.get::<_,bool>(4)? && seen.is_some_and(|t|(now-FRESH..=now).contains(&t));
        let value=json!({"slot":r.get::<_,i64>(0)?,"alias":r.get::<_,String>(1)?,"operator":r.get::<_,bool>(2)?,
            "retired":false,"local":local,"online":(!local).then_some(online),"stale":!local&&!online,"observed_at":seen});
        Ok((value,r.get::<_,Option<String>>(5)?))
    }).runtime()?.map(|row|{
        let (mut value,raw)=row.runtime()?;
        let inventory=raw.as_deref().map(Inventory::decode).transpose()?;
        value["projects"]=json!(inventory.as_ref().map(|i|&i.projects));
        value["operations"]=json!(inventory.as_ref().map(|i|&i.operations));
        value["combs"]=json!(inventory.as_ref().map(|i|&i.combs));
        Ok(value)
    }).collect()
}

#[test]
#[cfg(feature = "comb")]
fn maximum_projects_and_named_stores_fit_together() {
    use crate::federation::operations::{Policy, Project as Entry};
    let temp = crate::runtime::test_directory();
    let db = crate::runtime::open_for_enrollment(&temp.path().join("runtime.sqlite")).unwrap();
    db.execute("INSERT INTO dh_node VALUES(1,'11112222333344445555666677778888',2,'a','b',0,1,NULL,0,1000)",[]).unwrap();
    db.execute(
        "INSERT INTO dh_peers(slot,alias,operator,revision) VALUES(2,'local',0,1)",
        [],
    )
    .unwrap();
    let mut policy = Policy::default();
    policy.projects.insert(
        "api".into(),
        Entry {
            roles: Vec::new(),
            sandbox: crate::config::Sandbox::ReadOnly,
            cwd: "/tmp".into(),
        },
    );
    let available = PROJECT_BYTES - crate::runtime::api::encoded_len(&projects(&policy));
    let n = (available - 4) / 63;
    let entry = policy.projects.get_mut("api").unwrap();
    entry.roles = vec!["r".repeat(60); n];
    entry.roles.push("x".repeat(available - n * 63 - 2));
    assert_eq!(
        crate::runtime::api::encoded_len(&projects(&policy)),
        PROJECT_BYTES
    );
    check_projects(&policy).unwrap();
    for serial in 1..=16 {
        let id = format!("dh1.11112222333344445555666677778888.2.c.{serial}");
        db.execute("INSERT INTO dh_knowledge_roots(id,store,name,registration,binding) VALUES(?1,?2,?3,'test','test')",params![id,serde_json::to_string(&uuid::Uuid::new_v4()).unwrap(),"n".repeat(63)]).unwrap();
    }
    let data = Inventory::publish(&db, &policy).unwrap();
    assert_eq!(data.combs.len(), 16);
    policy
        .projects
        .get_mut("api")
        .unwrap()
        .roles
        .push("r".into());
    assert!(
        check_projects(&policy)
            .unwrap_err()
            .message()
            .contains("distributed.projects")
    );
}
