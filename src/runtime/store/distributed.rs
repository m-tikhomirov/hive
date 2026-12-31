//! Narrow writer jobs used by the authenticated peer transport.
use super::{Queries, Result};
use crate::{
    federation::directory::{self, Cut, Projection},
    runtime::Shared,
    sqlite::RuntimeResult as _,
};
use rusqlite::Connection;

impl Queries {
    pub(in crate::runtime) fn distributed(&self) -> &Connection {
        &self.connection
    }
}
impl Shared {
    pub(crate) async fn install_roster(
        &self,
        signed: crate::federation::Signed,
    ) -> Result<std::sync::Arc<crate::federation::Mesh>> {
        let installed = self
            .with(move |core| {
                let mesh = core.atomic(|core| {
                    let store = core.store();
                    store
                        .installation
                        .as_ref()
                        .ok_or_else(crate::federation::invalid)?
                        .install_update(&store.connection, signed)
                })?;
                directory::Inventory::publish(
                    core.store().distributed(),
                    &core.config().distributed,
                )?;
                core.retirement_notices()?;
                Ok(mesh)
            })
            .await?;
        installed.log_installation();
        Ok(installed)
    }
    pub(crate) async fn accept_inventory(
        &self,
        peer: i64,
        info: directory::Inventory,
    ) -> Result<()> {
        self.with(move |core| info.install(core.store().distributed(), peer))
            .await
    }
    pub(crate) async fn export_projection(&self, peer: i64) -> Result<(i64, Projection)> {
        self.with(move |core| {
            let db = core.store().distributed();
            let (policy, mut visible) = directory::projection(db, peer)?;
            crate::runtime::distributed::Scope::read(db)?.attention(&mut visible)?;
            Ok((policy, visible))
        })
        .await
    }
    pub(crate) async fn begin_snapshot(&self, peer: i64, policy: i64) -> Result<()> {
        self.with(move |core| {
            core.atomic(|core| directory::begin_snapshot(&core.store().connection, peer, policy))
        })
        .await
    }
    pub(crate) async fn apply_directory(&self, peer: i64, cut: Cut) -> Result<()> {
        self.with(move |core| core.atomic(|core| cut.install(&core.store().connection, peer)))
            .await
    }
    pub(crate) async fn disconnect_all_peers(&self) -> Result<()> {
        self.with(|core| {
            core.store()
                .connection
                .execute("UPDATE dh_peers SET connected=0 WHERE connected!=0", [])
                .runtime()?;
            Ok(())
        })
        .await
    }
    pub(crate) async fn disconnect_peer(&self, peer: i64) -> Result<()> {
        self.with(move |core| {
            core.atomic(|core| {
                core.store()
                    .connection
                    .execute("UPDATE dh_peers SET connected=0 WHERE slot=?1", [peer])
                    .runtime()?;
                Ok(())
            })
        })
        .await
    }
}
