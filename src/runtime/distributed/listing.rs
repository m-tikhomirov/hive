//! A node selector pages the owner directly. The bounded projection is a
//! fallback for disconnected owners, never a limit on what can be addressed.
use super::*;
use crate::federation::operations::{Operation, Reply};
impl Shared {
    pub(in crate::runtime) async fn local_listing(&self, args: &Value) -> Result<bool> {
        let Some(alias) = args["node"].as_str() else {
            return Ok(false);
        };
        if !self.enrolled {
            return Ok(true);
        }
        let alias = alias.to_owned();
        self.peer_reader()?.directory(move|q|q.distributed().query_row("SELECT EXISTS(SELECT 1 FROM dh_peers p JOIN dh_node n ON p.slot=n.slot WHERE p.alias=?1)",[alias],|r|r.get(0)).runtime()).await
    }

    pub(super) async fn route_listing(
        &self,
        caller: Caller,
        args: AgentsArgs,
    ) -> Result<Option<Route>> {
        let Some((peer, op)) = self
            .peer_reader()?
            .directory({
                let args = args.clone();
                move |q| {
                    if !caller.is_human() && caller.checked_agent(q)?.tool_catalog.number() < 3 {
                        return Err(denied());
                    }
                    let s = Scope::read(q.distributed())?;
                    let (owner, _, after, limit) = s.directory_query(&args)?;
                    let Some(owner) = owner.filter(|v| *v != s.slot) else {
                        return Ok(None);
                    };
                    Ok(Some((
                        owner,
                        Operation::Agents {
                            network: s.network,
                            owner,
                            after,
                            limit,
                        },
                    )))
                }
            })
            .await?
        else {
            return Ok(None);
        };
        let result = self.rpc(peer, op).await;
        self.peer_reader()?
            .directory(move |q| {
                let s = Scope::read(q.distributed())?;
                if s.directory_query(&args)?.0 != Some(peer) {
                    return Err(denied());
                }
                let value = match result {
                    Ok(Reply::View { value }) => value,
                    Ok(_) => return Err(invalid()),
                    Err(error) if error.code() == "daemon_unavailable" => {
                        let mut page = s.list(&args)?;
                        if page["agents"].as_array().is_none_or(Vec::is_empty) {
                            return Err(error);
                        }
                        page["cached"] = json!(true);
                        for item in page["agents"].as_array_mut().ok_or_else(invalid)? {
                            item["online"] = json!(false);
                            item["stale"] = json!(true);
                        }
                        page
                    }
                    Err(error) => return Err(error),
                };
                Ok(Some(Route::Reply(value)))
            })
            .await
    }
}
impl Scope<'_> {
    pub(super) fn owner_listing(
        &self,
        peer: i64,
        network: String,
        owner: i64,
        (after, limit): (i64, i64),
    ) -> Result<Value> {
        if owner != self.slot
            || self.network != network
            || peer == owner
            || !self.member(peer)?
            || after < 0
            || !(1..=200).contains(&limit)
        {
            return Err(denied());
        }
        let now = crate::state::now();
        let mut stmt=self.db.prepare_cached("SELECT b.serial,p.alias,json_extract(a.data,'$.name'),json_extract(a.data,'$.role'),a.state
             FROM dh_retained b CROSS JOIN agents a ON a.id=b.local CROSS JOIN dh_peers p ON p.slot=b.issuer
             WHERE b.issuer=?1 AND b.serial>?2 AND a.ended_at IS NULL AND json_extract(a.data,'$.tool_catalog')=3
             ORDER BY b.serial LIMIT ?3").runtime()?;
        let mut agents=stmt.query_map(params![owner,after,limit+1],|r|{
            let id=self.id(owner,Kind::Agent,r.get(0)?);
            Ok(json!({"id":id,"node":r.get::<_,String>(1)?,"name":r.get::<_,Option<String>>(2)?,
                "role":r.get::<_,Option<String>>(3)?,"state":r.get::<_,String>(4)?,"remote":true,
                "observed_at":now,"online":true,"stale":false,"cached":false,"federation_capable":true,
                "ended":false,"exported":true}))
        }).runtime()?.collect::<rusqlite::Result<Vec<_>>>().runtime()?;
        let next = if i64::try_from(agents.len()).map_err(|e| invalid().with_source(e))? > limit {
            agents.pop();
            agents.last().map(|v| &v["id"])
        } else {
            None
        };
        Ok(json!({"agents":agents,"next_directory_after":next,"next_after":null,"cached":false}))
    }
}
pub(super) fn valid_page(v: &Value, network: &str, owner: i64, mut after: i64, limit: i64) -> bool {
    let Some(rows) = v["agents"].as_array() else {
        return false;
    };
    let Ok(n) = i64::try_from(rows.len()) else {
        return false;
    };
    if n > limit || v["cached"] != false || v.get("next_after") != Some(&Value::Null) {
        return false;
    }
    for a in rows {
        let Some(id) = a["id"].as_str().and_then(|v| v.parse::<Id>().ok()) else {
            return false;
        };
        if id.federation != network
            || id.issuer != owner
            || id.kind != Kind::Agent
            || id.serial <= after
            || a["cached"] != false
            || a["remote"] != true
            || a["online"] != true
            || a["stale"] != false
            || !a["observed_at"].is_u64()
            || !a["node"]
                .as_str()
                .is_some_and(crate::federation::id::valid_alias)
            || a["state"]
                .as_str()
                .and_then(crate::runtime::domain::AgentState::parse)
                .is_none()
            || !["name", "role"]
                .iter()
                .all(|k| a[*k].is_null() || a[*k].is_string())
        {
            return false;
        }
        after = id.serial;
    }
    v.get("next_directory_after") == Some(&Value::Null)
        || n == limit
            && rows
                .last()
                .is_some_and(|row| row["id"] == v["next_directory_after"])
}
