//! Offline enrollment and non-rewindable allocation outside state backups.
use super::{
    B64, Command, Deserialize, Error, Lock, Path, PathBuf, Result, Serialize, Value,
    authority::{Member, Roster, Signed},
    damaged, denied, exclusive, invalid, json, load, save, state, transport,
};
use super::{encode, files};
use crate::cli::federation_input as input;
use crate::sqlite::RuntimeResult as _;
use base64::Engine as _;
use hive_input::Code;
#[cfg(feature = "comb")]
use rusqlite::OptionalExtension;
use rusqlite::{Connection, params};
use std::{cell::RefCell, os::unix::fs::MetadataExt, sync::Arc};

const RANGE: i64 = 1 << 30;

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Key {
    format: u32,
    pub certificate: String,
    pub secret: String,
}
pub(super) fn keygen(dir: &Path) -> Result<Value> {
    let _lock = super::prepare_private(dir, "federation keygen", "--identity")?;
    let key = rcgen::generate_simple_self_signed(vec![transport::HOST.to_owned()])
        .map_err(|e| invalid().with_source(e))?;
    let key = Key {
        format: 1,
        certificate: B64.encode(key.cert.der()),
        secret: B64.encode(key.signing_key.serialize_der()),
    };
    save(&dir.join("key.json"), &key, false)?;
    Ok(json!({"certificate":key.certificate}))
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Binding {
    format: u32,
    trust: hive_input::compatibility::Mesh,
    federation: String,
    slot: i64,
    authority: String,
    directory: PathBuf,
    root: PathBuf,
    device: u64,
    inode: u64,
    runtime: String,
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Anchor {
    format: u32,
    #[serde(deserialize_with = "hive_input::decode::object")]
    binding: Binding,
    #[serde(deserialize_with = "hive_input::decode::object")]
    key: Key,
    #[serde(deserialize_with = "hive_input::decode::object")]
    signed: Signed,
    ceiling: i64,
    paused: bool,
    fenced: bool,
}
impl Anchor {
    fn path(&self) -> PathBuf {
        self.binding.directory.join("enrollment.json")
    }
    fn roster(&self) -> Result<Roster> {
        let roster = self.signed.verify(&self.binding.authority)?;
        if self.format != 1
            || self.key.format != 1
            || self.binding.format != 1
            || self.ceiling < 0
            || roster.federation != self.binding.federation
            || roster.member(self.binding.slot)?.certificate != self.key.certificate
        {
            return Err(damaged());
        }
        Ok(roster)
    }
    fn check_root(&self, root: &Path) -> Result<()> {
        let b = &self.binding;
        let root = root.canonicalize().map_err(Error::state_io_from)?;
        if root != b.root
            || b.directory.canonicalize().map_err(Error::state_io_from)? != b.directory
        {
            return Err(damaged());
        }
        let meta = state::checked_metadata(&root, true)?;
        if (meta.dev(), meta.ino()) != (b.device, b.inode)
            && !files::identity::saved(
                (b.device, b.inode),
                (meta.dev(), meta.ino()),
                files::identity::parent_device(&root).map_err(Error::state_io_from)?,
            )
            .is_match()
        {
            return Err(damaged());
        }
        Ok(())
    }
    fn validate(&self, root: &Path, db: &Connection) -> Result<transport::Mesh> {
        self.check_root(root)?;
        let roster = self.roster()?;
        let b = &self.binding;
        if self.fenced
            || db
                .query_row(
                    "SELECT identity FROM runtime_identity WHERE id=1",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .runtime()?
                != b.runtime
        {
            return Err(damaged());
        }
        self.check_registration(db, &roster)?;
        Ok(transport::Mesh::new(&self.key, roster, b.slot)?
            .with_proof(self.signed.clone(), b.authority.clone()))
    }
    fn check_registration(&self, db: &Connection, roster: &Roster) -> Result<()> {
        let b = &self.binding;
        if !registered(db)? {
            if self.ceiling != 0
                || db
                    .query_row("SELECT EXISTS(SELECT 1 FROM dh_ids)", [], |r| {
                        r.get::<_, bool>(0)
                    })
                    .runtime()?
            {
                return Err(damaged());
            }
            return Ok(());
        }
        let ok=db.query_row("SELECT federation=?1 AND slot=?2 AND authority=?3 AND anchor=?4 AND revision<=?5
            AND operator=?6 AND ceiling<=?7 AND used<=ceiling
            AND NOT EXISTS(SELECT 1 FROM dh_ids b WHERE (issuer=dh_node.slot AND serial>dh_node.used)
                OR (issuer!=dh_node.slot AND (kind<>'m' OR NOT EXISTS(SELECT 1 FROM dh_inbound i
                        WHERE i.message=b.local AND i.peer=b.issuer AND i.serial=b.serial))))
            AND NOT EXISTS(SELECT 1 FROM dh_inbound i WHERE i.peer=dh_node.slot OR i.issuer<>CASE WHEN i.operation IS NULL THEN i.peer ELSE dh_node.slot END OR NOT EXISTS(
                SELECT 1 FROM dh_ids b WHERE b.kind='m' AND b.local=i.message AND b.issuer=i.issuer AND b.serial=i.serial))
            AND NOT EXISTS(SELECT 1 FROM agents a WHERE (dh_node.scan_after IS NULL OR a.id<=dh_node.scan_after)
               AND NOT EXISTS(SELECT 1 FROM dh_ids WHERE kind='a' AND local=a.id))
            AND NOT EXISTS(SELECT 1 FROM dh_ids WHERE kind='a' AND local>dh_node.scan_after)
            FROM dh_node WHERE id=1",params![b.federation,b.slot,b.authority,b.directory.to_str().ok_or_else(invalid)?,
            roster.revision,roster.member(b.slot)?.operator,self.ceiling],|r|r.get::<_,bool>(0)).runtime()?;
        if !ok {
            return Err(damaged());
        }
        Ok(())
    }
    fn store(&self) -> Result<()> {
        save(&self.path(), self, true)
    }
    // No transaction or socket observes a serial until the external durable
    // ceiling has risen. An ambiguous publication burns this range on restart.
    fn reserve(&mut self) -> Result<(i64, i64)> {
        let stored: Anchor = load(&self.path())?;
        if encode(&stored)? != encode(self)? {
            return Err(damaged());
        }
        let old = self.ceiling;
        if old == i64::MAX {
            return Err(damaged());
        }
        self.ceiling = old.saturating_add(RANGE);
        self.store()?;
        Ok((old, self.ceiling))
    }
}
fn binding(
    root: &Path,
    db: &Connection,
    dir: &Path,
    authority: &str,
    (roster, slot): (&Roster, i64),
) -> Result<Binding> {
    let root = root.canonicalize().map_err(Error::state_io_from)?;
    let directory = dir.canonicalize().map_err(Error::state_io_from)?;
    if directory.starts_with(&root) || root.starts_with(&directory) {
        return Err(invalid());
    }
    let meta = state::checked_metadata(&root, true)?;
    let runtime = db
        .query_row(
            "SELECT identity FROM runtime_identity WHERE id=1",
            [],
            |r| r.get(0),
        )
        .runtime()?;
    Ok(Binding {
        format: 1,
        trust: hive_input::compatibility::Mesh::TrustedMesh,
        root,
        directory,
        authority: authority.into(),
        federation: roster.federation.clone(),
        slot,
        device: meta.dev(),
        inode: meta.ino(),
        runtime,
    })
}

fn pointer(root: &Path) -> PathBuf {
    root.join("federation/binding.json")
}

fn selected_roster(command: &'static str, roster: &Path) -> Result<Signed> {
    let bad = || {
        input(
            command,
            "--roster",
            Code::InvalidFile,
            "a private mode-0600 signed roster from federation roster",
        )
    };
    let bytes = files::read(roster)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::InvalidData
                || e.kind() == std::io::ErrorKind::InvalidInput
                || crate::os::input_path_error(&e)
            {
                bad().with_source(e)
            } else {
                Error::state_io_from(e)
            }
        })?
        .ok_or_else(bad)?;
    let signed: Signed = super::parse_record(&bytes).map_err(|e| {
        if e.code() == "newer_format" {
            e
        } else {
            bad().with_source(e)
        }
    })?;
    super::binary(&signed.payload).map_err(|e| bad().with_source(e))?;
    if super::binary(&signed.signature)
        .map_err(|e| bad().with_source(e))?
        .len()
        != 64
    {
        return Err(bad());
    }
    Ok(signed)
}

fn verify_selected(signed: &Signed, key: &str, command: &'static str) -> Result<Roster> {
    let payload = signed.authenticate(key).map_err(|e| {
        if command == "federation join" {
            input(
                command,
                "--authority-key",
                Code::InvalidValue,
                "the verified authority key matching the signed roster",
            )
        } else {
            input(
                command,
                "--roster",
                Code::InvalidFile,
                "a roster signed by the enrolled authority",
            )
        }
        .with_source(e)
    })?;
    Signed::authenticated_roster(&payload).map_err(|e| {
        if e.code() == "newer_format" {
            e
        } else {
            input(
                command,
                "--roster",
                Code::InvalidFile,
                "a valid signed roster from federation roster",
            )
            .with_source(e)
        }
    })
}

fn bad_identity() -> Error {
    input(
        "federation join",
        "--identity",
        Code::InvalidPath,
        "a dedicated keygen directory admitted to this roster, outside and separate from the state root",
    )
}
fn bad_key() -> Error {
    input(
        "federation join",
        "--identity",
        Code::InvalidFile,
        "an intact private keygen directory with a mode-0600 key matching the admitted certificate",
    )
}
fn selected_key(path: &Path, bad: impl Fn() -> Error) -> Result<Key> {
    state::check_path(path, false).map_err(|e| super::selected_path(e, &bad))?;
    load(path).map_err(|e| {
        if e.code() == "newer_format"
            || (e.code() == "state_io"
                && !e.is_input_path_error()
                && e.io_kind() != Some(std::io::ErrorKind::InvalidData))
        {
            e
        } else {
            bad().with_source(e)
        }
    })
}
fn join_identity(root: &Path, dir: &Path) -> Result<(PathBuf, PathBuf)> {
    let directory = files::absolute(dir).map_err(|e| {
        if e.kind() == std::io::ErrorKind::InvalidData {
            bad_identity().with_source(e)
        } else {
            super::path_error(e, bad_identity)
        }
    })?;
    let state_path = files::absolute(root).map_err(Error::state_io_from)?;
    if directory.starts_with(&state_path) || state_path.starts_with(&directory) {
        return Err(bad_identity());
    }
    state::check_path(dir, true).map_err(|e| super::selected_path(e, bad_identity))?;
    if let Some(lock) = files::optional_metadata(&dir.join("lock"))
        .map_err(|e| super::path_error(e, bad_identity))?
    {
        state::check_metadata(&lock, false).map_err(|e| super::selected_path(e, bad_identity))?;
        if lock.mode() & 0o600 != 0o600 {
            return Err(bad_identity());
        }
    }
    Ok((directory, dir.join("key.json")))
}
fn join(root: &Path, dir: &Path, roster: &Path, authority: &str) -> Result<Value> {
    let signed = selected_roster("federation join", roster)?;
    let list = verify_selected(&signed, authority, "federation join")?;
    let (directory, path) = join_identity(root, dir)?;
    let key = selected_key(&path, bad_key)?;
    let me = list
        .members
        .iter()
        .find(|m| m.certificate == key.certificate && m.generation == 1 && !m.retired)
        .ok_or_else(bad_identity)?;
    transport::Mesh::new(&key, list.clone(), me.slot).map_err(|e| bad_key().with_source(e))?;
    // No state creation or maintenance lock until the selected inputs agree.
    // Use the verified roster snapshot, and recheck the identity under its lock.
    let _maintenance = crate::runtime::maintenance_lock(root)?;
    let _guard = exclusive(dir)?;
    let locked: Key = load(&path)?;
    if locked.secret != key.secret
        || locked.certificate != key.certificate
        || dir.canonicalize().map_err(Error::state_io_from)? != directory
    {
        return Err(damaged());
    }
    let path = root.join("runtime/runtime.sqlite");
    if enrollment_present(root)? && !state::database::check_files(&path)? {
        return Err(damaged());
    }
    let db = &crate::runtime::open_for_enrollment(&path)?;
    if me.operator
        && db
            .query_row("SELECT EXISTS(SELECT 1 FROM agents)", [], |r| {
                r.get::<_, bool>(0)
            })
            .runtime()?
    {
        return Err(denied());
    }
    let b = binding(root, db, dir, authority, (&list, me.slot))?;
    let entry = Anchor {
        format: 1,
        binding: b,
        key,
        signed,
        ceiling: 0,
        paused: false,
        fenced: false,
    };
    // A retry can finish either side of the root pointer publication.
    if entry.path().try_exists().map_err(Error::state_io_from)? {
        let existing: Anchor = load(&entry.path())?;
        existing.validate(root, db)?;
        if existing.binding != entry.binding || existing.signed.payload != entry.signed.payload {
            return Err(damaged());
        }
    } else {
        if enrollment_present(root)? || has_evidence(db)? {
            return Err(damaged());
        }
        save(&entry.path(), &entry, false)?;
    }
    state::directory(&root.join("federation"))?;
    save(&pointer(root), &entry.binding, false)?;
    // Both local witnesses must be present before acknowledging enrollment.
    // An interrupted join can finish this write on retry or at first startup.
    register(db, &entry.binding, &list, me)?;
    Ok(json!({"slot":me.slot,"alias":me.alias,"federation":list.federation}))
}

fn register(db: &Connection, binding: &Binding, roster: &Roster, member: &Member) -> Result<()> {
    if !registered(db)? {
        db.execute("INSERT INTO dh_node(id,federation,slot,anchor,authority,revision,used,ceiling,operator)
            VALUES(1,?1,?2,?3,?4,?5,0,0,?6)",
            params![binding.federation,binding.slot,binding.directory.to_str().ok_or_else(invalid)?,binding.authority,roster.revision,member.operator]).runtime()?;
    }
    Ok(())
}
fn has_evidence(db: &Connection) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM dh_node) OR EXISTS(SELECT 1 FROM dh_ids)",
        [],
        |r| r.get(0),
    )
    .runtime()
}
fn registered(db: &Connection) -> Result<bool> {
    db.query_row("SELECT EXISTS(SELECT 1 FROM dh_node)", [], |r| r.get(0))
        .runtime()
}
fn read(root: &Path) -> Result<Anchor> {
    let binding: Binding = load(&pointer(root))?;
    let anchor: Anchor = load(&binding.directory.join("enrollment.json"))?;
    if anchor.binding != binding {
        return Err(damaged());
    }
    Ok(anchor)
}
fn view(anchor: &Anchor) -> Result<Value> {
    let list = anchor.roster()?;
    let members: Vec<Value> = list
        .members
        .iter()
        .map(|m| {
            json!({"slot":m.slot,"alias":m.alias,
        "operator":m.operator,"retired":m.retired})
        })
        .collect();
    Ok(
        json!({"federation":list.federation,"slot":anchor.binding.slot,
        "revision":list.revision,"paused":anchor.paused,"fenced":anchor.fenced,"nodes":members}),
    )
}
pub(crate) fn identity_directory(root: &Path) -> Result<Option<PathBuf>> {
    if !enrollment_present(root)? {
        return Ok(None);
    }
    let anchor = read(root)?;
    anchor.check_root(root)?;
    Ok(Some(anchor.binding.directory))
}
pub(super) fn nodes(root: &Path) -> Result<Value> {
    match inspect(root)? {
        None => Ok(json!({"nodes":[],"enrolled":false})),
        Some(anchor) if anchor.fenced => view(&anchor),
        Some(_) => {
            let _admission = state::State::new(root.to_owned())?.admission()?;
            let path = root.join("runtime/runtime.sqlite");
            if !state::database::check_files(&path)? {
                return Err(damaged());
            }
            let db = state::database::read_connection(&path)?;
            let tx = db.unchecked_transaction().runtime()?;
            let anchor = read(root)?;
            if anchor.fenced {
                return view(&anchor);
            }
            anchor.validate(root, &tx)?;
            let mut result = view(&anchor)?;
            // The daemon may not have run since join or offline refresh.
            // A cached row cannot add, rename or revive a signed member.
            let revision: i64 = tx
                .query_row("SELECT revision FROM dh_node", [], |r| r.get(0))
                .runtime()?;
            let rows = if result["revision"] == revision {
                super::directory::members(&tx, anchor.paused)?
            } else {
                Vec::new()
            };
            for node in result["nodes"].as_array_mut().ok_or_else(damaged)? {
                let local = node["slot"] == anchor.binding.slot;
                node["local"] = json!(local);
                node["online"] = json!((!local).then_some(false));
                node["stale"] = json!(!local);
                node["observed_at"] = Value::Null;
                if node["retired"] != true
                    && let Some(row) = rows.iter().find(|v| v["slot"] == node["slot"])
                {
                    for field in [
                        "online",
                        "stale",
                        "observed_at",
                        "projects",
                        "combs",
                        "operations",
                    ] {
                        node[field] = row[field].clone();
                    }
                }
            }
            tx.commit().runtime()?;
            Ok(result)
        }
    }
}

// The dedicated directory itself is enrollment evidence even when the
// binding file is missing. Recognizing this must never require opening a
// predecessor database or touching a migration in progress.
pub(crate) fn enrollment_present(root: &Path) -> Result<bool> {
    let dir = root.join("federation");
    let Some(metadata) = files::optional_metadata(&dir).map_err(Error::state_io_from)? else {
        return Ok(false);
    };
    state::check_metadata(&metadata, true)?;
    Ok(true)
}

// A replacement uses a new, empty controller. The damaged source is only
// metadata: never take its admission lock, inspect its marker or open SQLite.
// A signed source role is still binding when a pointer is present.
pub(crate) fn replacement_source(root: &Path) -> Result<()> {
    if enrollment_present(root)? {
        let anchor = read(root)?;
        anchor.check_root(root)?;
        if anchor.fenced || anchor.roster()?.member(anchor.binding.slot)?.operator {
            return Err(denied());
        }
    }
    Ok(())
}

// A read-only installer plan runs before the upgrade tool is installed.
// The apply path checks normal worker admission independently.
pub(crate) fn plan_setup(root: &Path) -> Result<()> {
    if !enrollment_present(root)?
        && root
            .join("format")
            .try_exists()
            .map_err(Error::state_io_from)?
        && state::predates_federation(root)?
    {
        return Ok(());
    }
    super::require_worker(root)
}

// On a standalone root a damaged marker or database is reported by the
// original per-profile checks. It is not itself evidence of enrollment.
// This observation never authorizes setup, login, models or daemon work.
pub(crate) fn doctor_operator(root: &Path) -> Result<bool> {
    if enrollment_present(root)? {
        return operator_only(root);
    }
    let evidence = || -> Result<bool> {
        let path = root.join("runtime/runtime.sqlite");
        if !path.try_exists().map_err(Error::state_io_from)? {
            return Ok(false);
        }
        // A read-only SQLite open can publish sidecars. Exclude migrations
        // and reject a predecessor, newer or pending root before SQLite.
        let _admission = state::State::new(root.to_owned())?.admission()?;
        if !state::database::check_files(&path)? {
            return Ok(false);
        }
        let db = state::database::read_connection(&path)?;
        for table in ["dh_node", "dh_ids"] {
            if db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
                    [table],
                    |r| r.get::<_, bool>(0),
                )
                .runtime()?
            {
                let query = if table == "dh_node" {
                    "SELECT EXISTS(SELECT 1 FROM dh_node)"
                } else {
                    "SELECT EXISTS(SELECT 1 FROM dh_ids)"
                };
                if db.query_row(query, [], |r| r.get::<_, bool>(0)).runtime()? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    };
    match evidence() {
        Ok(true) => Err(damaged()),
        Ok(false) => Ok(false),
        Err(error) => {
            crate::observability::observation_failed("doctor_enrollment", &error);
            Ok(false)
        }
    }
}

pub(crate) fn operator_only(root: &Path) -> Result<bool> {
    let Some(anchor) = inspect(root)? else {
        return Ok(false);
    };
    if anchor.fenced {
        return Err(damaged());
    }
    Ok(anchor.roster()?.member(anchor.binding.slot)?.operator)
}

fn inspect(root: &Path) -> Result<Option<Anchor>> {
    if !root.try_exists().map_err(Error::state_io_from)? {
        return Ok(None);
    }
    let path = root.join("runtime/runtime.sqlite");
    if !enrollment_present(root)? && !path.try_exists().map_err(Error::state_io_from)? {
        return Ok(None);
    }
    let _admission = state::State::new(root.to_owned())?.admission()?;
    if !enrollment_present(root)? {
        if state::database::check_files(&path)?
            && has_evidence(&state::database::read_connection(&path)?)?
        {
            return Err(damaged());
        }
        return Ok(None);
    }
    // Publishing a new ceiling may unlink the descriptor a reader just opened.
    // Retry once with a fresh descriptor, always taking the SQL snapshot first.
    inspect_enrolled(root, &path)
        .or_else(|_| inspect_enrolled(root, &path))
        .map(Some)
}
fn inspect_enrolled(root: &Path, path: &Path) -> Result<Anchor> {
    let anchor = read(root)?;
    anchor.check_root(root)?;
    if anchor.fenced {
        return Ok(anchor);
    }
    if !state::database::check_files(path)? {
        return Err(damaged());
    }
    let db = state::database::read_connection(path)?;
    let tx = db.unchecked_transaction().runtime()?;
    state::database::schema::validate(&tx)?;
    let anchor = read(root)?;
    anchor.validate(root, &tx)?;
    tx.commit().runtime()?;
    Ok(anchor)
}
#[cfg(feature = "comb")]
use comb_protocol::service::auth::Connection as Bridge;

#[cfg(feature = "comb")]
fn selected_bridge(file: &Path) -> Result<Bridge> {
    Bridge::read(file).map_err(bridge_error)
}
#[cfg(feature = "comb")]
fn bridge_error(e: comb_protocol::Error) -> Error {
    use std::error::Error as _;
    if e.code == comb_protocol::ErrorCode::NewerFormat {
        return crate::compatibility::newer().with_source(e);
    }
    let mut source = e.source();
    while let Some(cause) = source {
        if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            if !crate::os::input_path_error(io) && io.kind() != std::io::ErrorKind::InvalidData {
                return Error::state_io("Cannot safely access Hive state.").with_source(e);
            }
            break;
        }
        source = cause.source();
    }
    input(
        "federation export-comb",
        "--credential-file",
        Code::InvalidFile,
        "a private Comb bridge connection file for this knowledge root",
    )
    .with_source(e)
}
pub(super) fn manage(root: &Path, cmd: &Command) -> Result<Value> {
    if matches!(cmd, Command::Doctor) {
        return nodes(root);
    }
    if let Command::Join {
        identity,
        roster,
        authority_key,
    } = cmd
    {
        return join(
            root,
            &super::directory_argument(identity, bad_identity)?,
            roster,
            authority_key,
        );
    }
    #[cfg(feature = "comb")]
    let bridge = match cmd {
        Command::ExportComb {
            credential_file, ..
        } => Some(selected_bridge(credential_file)?),
        _ => None,
    };
    if !enrollment_present(root)? && inspect(root)?.is_none() {
        return Err(Error::unsupported_operation(
            "This installation is not enrolled. Run hivectl federation join before managing membership.",
        ));
    }
    if let Command::Lookup { agent } = cmd {
        let _admission = state::State::new(root.to_owned())?.admission()?;
        let anchor = inspect(root)?.ok_or_else(denied)?;
        if anchor.fenced {
            return Err(denied());
        }
        let db = state::database::read_connection(&root.join("runtime/runtime.sqlite"))?;
        let id = super::directory::agent_id(&db, &agent.to_string())?;
        return Ok(json!({"agent_id":id}));
    }
    let _guard = crate::runtime::maintenance_lock(root)?;
    if !enrollment_present(root)? {
        return Err(damaged());
    }
    if matches!(cmd, Command::Fence) {
        let saved: Binding = load(&pointer(root))?;
        let _identity = exclusive(&saved.directory)?;
        let mut anchor = read(root)?;
        anchor.check_root(root)?;
        anchor.fenced = true;
        anchor.store()?;
        return view(&anchor);
    }
    let path = root.join("runtime/runtime.sqlite");
    if !state::database::check_files(&path)? {
        return Err(damaged());
    }
    let db = crate::runtime::open_for_enrollment(&path)?;
    let binding: Binding = load(&pointer(root))?;
    let _identity = exclusive(&binding.directory)?;
    let mut anchor = read(root)?;
    anchor.validate(root, &db)?;
    if binding != anchor.binding {
        return Err(damaged());
    }
    #[cfg(feature = "comb")]
    if let Command::ExportComb {
        name,
        knowledge_root,
        credential_file,
    } = cmd
    {
        return export_comb(
            &db,
            &binding,
            &mut anchor,
            (name.as_deref(), knowledge_root),
            (credential_file, bridge.ok_or_else(invalid)?),
        );
    }
    edit_enrollment(root, &db, cmd, &binding, &mut anchor)
}
fn edit_enrollment(
    root: &Path,
    db: &Connection,
    cmd: &Command,
    binding: &Binding,
    anchor: &mut Anchor,
) -> Result<Value> {
    match cmd {
        Command::RetireComb { comb_id } => {
            let tx = db.unchecked_transaction().runtime()?;
            if tx
                .execute(
                    "UPDATE dh_knowledge_roots SET retired=1 WHERE id=?1",
                    [comb_id],
                )
                .runtime()?
                != 1
            {
                return Err(denied());
            }
            // A retired binding can never run again. Keep its operation
            // identities but release any unresolved payload quota.
            tx.execute("UPDATE dh_knowledge_writes SET request=NULL WHERE binding=?1 AND request IS NOT NULL",[comb_id]).runtime()?;
            tx.commit().runtime()?;
            return Ok(json!({"comb_id":comb_id,"retired":true}));
        }
        Command::Skip { message } => {
            let id: super::id::Id = message.parse()?;
            if id.kind != super::id::Kind::Message
                || id.issuer != binding.slot
                || id.federation != anchor.roster()?.federation
            {
                return Err(denied());
            }
            let changed=db.execute("UPDATE dh_outbox AS o SET skip=1 WHERE state='queued_remote' AND message=(SELECT local FROM dh_ids WHERE issuer=?1 AND serial=?2 AND kind='m') AND seq=(SELECT min(seq) FROM dh_outbox WHERE peer=o.peer AND state='queued_remote')",rusqlite::params![id.issuer,id.serial]).runtime()?;
            if changed != 1 {
                return Err(denied());
            }
            return Ok(json!({"message_id":message,"skip":true}));
        }
        Command::Pause => anchor.paused = true,
        Command::Resume => anchor.paused = false,

        Command::Refresh { roster, new_key } => {
            refresh(binding, anchor, roster, new_key.as_deref())?;
            anchor.validate(root, db)?;
        }
        _ => return Err(invalid()),
    }
    anchor.store()?;
    view(anchor)
}

fn key_argument(code: Code) -> Error {
    input(
        "federation refresh",
        "--new-key",
        code,
        "the unused keygen subdirectory of this identity matching its new roster certificate, only when rotating",
    )
}
fn rotation_path(binding: &Binding, dir: &Path) -> Result<PathBuf> {
    let bad = || key_argument(Code::InvalidPath);
    let dir = super::directory_argument(dir, bad)?;
    let path = dir.canonicalize().map_err(|e| super::path_error(e, bad))?;
    if path == binding.directory
        || !path.starts_with(&binding.directory)
        || path
            .join("enrollment.json")
            .try_exists()
            .map_err(|e| super::path_error(e, bad))?
    {
        return Err(bad());
    }
    for (name, folder) in [
        (dir.clone(), true),
        (dir.join("key.json"), false),
        (dir.join("lock"), false),
    ] {
        state::check_path(&name, folder).map_err(|e| super::selected_path(e, bad))?;
    }
    Ok(path)
}
fn rotation_key(binding: &Binding, dir: &Path, updated: &Roster) -> Result<Key> {
    let selected = rotation_path(binding, dir)?;
    let _lock = Lock::acquire_existing(&selected.join("lock"))?;
    if rotation_path(binding, dir)? != selected {
        return Err(key_argument(Code::InvalidPath));
    }
    let key = selected_key(&selected.join("key.json"), || {
        key_argument(Code::InvalidFile)
    })?;
    if key.format != 1 || key.certificate != updated.member(binding.slot)?.certificate {
        return Err(key_argument(Code::InvalidValue));
    }
    transport::Mesh::new(&key, updated.clone(), binding.slot)
        .map_err(|e| key_argument(Code::InvalidFile).with_source(e))?;
    Ok(key)
}
pub(super) fn check_update(old: &Roster, updated: &Roster) -> Result<()> {
    if updated.revision <= old.revision
        || updated.federation != old.federation
        || updated.members.len() < old.members.len()
        || old.members.iter().zip(&updated.members).any(|(a, b)| {
            a.operator != b.operator
                || (a.retired && a != b)
                || if a.certificate == b.certificate {
                    a.generation != b.generation
                } else {
                    a.generation >= b.generation
                }
        })
    {
        return Err(damaged());
    }
    Ok(())
}

fn refresh(
    binding: &Binding,
    anchor: &mut Anchor,
    roster: &Path,
    new_key: Option<&Path>,
) -> Result<()> {
    let signed = selected_roster("federation refresh", roster)?;
    let updated = verify_selected(&signed, &binding.authority, "federation refresh")?;
    let old = anchor.roster()?;
    if updated.federation == old.federation
        && (updated.revision < old.revision
            || (updated.revision == old.revision && signed.payload == anchor.signed.payload))
    {
        return Err(input(
            "federation refresh",
            "--roster",
            Code::InvalidValue,
            "a newer signed roster revision than the installed one",
        ));
    }
    check_update(&old, &updated)?;
    let member = updated.member(binding.slot).map_err(|e| {
        input(
            "federation refresh",
            "--roster",
            Code::InvalidValue,
            "a roster that retains this installation as an active member",
        )
        .with_source(e)
    })?;
    if let Some(dir) = new_key {
        if anchor.key.certificate == member.certificate {
            return Err(key_argument(Code::ConflictingArguments));
        }
        anchor.key = rotation_key(binding, dir, &updated)?;
    } else if anchor.key.certificate != member.certificate {
        return Err(key_argument(Code::MissingArgument));
    }
    anchor.signed = signed;
    Ok(())
}
#[cfg(feature = "comb")]
fn registered_comb(db: &Connection, name: &str) -> Result<Option<(String, String, String)>> {
    db.query_row(
        "SELECT id,registration,binding FROM dh_knowledge_roots WHERE store=?1 AND retired=0",
        [name],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        },
    )
    .optional()
    .runtime()
}
#[cfg(feature = "comb")]
fn export_directory(
    knowledge_root: &Path,
    credential_file: &Path,
    binding: &Binding,
) -> Result<(PathBuf, std::fs::Metadata)> {
    let root = knowledge_root
        .canonicalize()
        .map_err(Error::state_io_from)?;
    let metadata = root.symlink_metadata().map_err(Error::state_io_from)?;
    if !credential_file.is_absolute()
        || root.as_os_str() != knowledge_root.as_os_str()
        || !metadata.is_dir()
        || binding.directory.starts_with(&root)
        || root.starts_with(&binding.directory)
    {
        return Err(denied());
    }
    Ok((root, metadata))
}
#[cfg(feature = "comb")]
fn check_export_capacity(db: &Connection) -> Result<()> {
    if db
        .query_row(
            "SELECT count(*) FROM dh_knowledge_roots WHERE retired=0",
            [],
            |r| r.get::<_, i64>(0),
        )
        .runtime()?
        >= 16
    {
        return Err(Error::unsupported_operation(
            "This node already exports 16 Combs. Retire one with hivectl federation retire-comb before registering another.",
        ));
    }
    Ok(())
}
#[cfg(feature = "comb")]
fn export_comb(
    db: &Connection,
    binding: &Binding,
    anchor: &mut Anchor,
    (label, knowledge_root): (Option<&str>, &Path),
    (credential_file, connection): (&Path, Bridge),
) -> Result<Value> {
    use comb_protocol::service::export::Binding as Record;
    if anchor.fenced || anchor.paused || anchor.roster()?.member(binding.slot)?.operator {
        return Err(denied());
    }
    let (root, metadata) = export_directory(knowledge_root, credential_file, binding)?;
    let store = connection.credential.comb_id;
    let name = String::from_utf8(encode(&store)?).map_err(|e| invalid().with_source(e))?;
    let prior = registered_comb(db, &name)?;
    let record = |export| Record {
        format: 1,
        export,
        root,
        device: metadata.dev(),
        inode: metadata.ino(),
        store,
        bridge: connection.credential.id,
        credential_file: credential_file.to_path_buf(),
        socket: connection.socket,
    };
    if let Some((id, path, saved)) = prior {
        let value = record(id.clone());
        if encode(&value)? != saved.as_bytes() || load::<Record>(Path::new(&path))? != value {
            return Err(denied());
        }
        let old: String = db
            .query_row(
                "SELECT name FROM dh_knowledge_roots WHERE id=?1",
                [&id],
                |r| r.get(0),
            )
            .runtime()?;
        if label.is_some_and(|s| s != old) {
            return Err(input(
                "federation export-comb",
                "--name",
                Code::ConflictingArguments,
                "omit --name or use the registered name for this Comb",
            ));
        }
        return Ok(json!({"comb_id":id,"registration":path,"name":old}));
    }
    check_export_capacity(db)?;
    // Reserve before publication. Failure burns the ID even if the
    // external record was committed but SQLite was never updated.
    let (used, ceiling) = anchor.reserve()?;
    let serial = used + 1;
    let id = super::id::Id {
        federation: binding.federation.clone(),
        issuer: binding.slot,
        kind: super::id::Kind::Comb,
        serial,
    }
    .to_string();
    let label = label.map_or_else(|| format!("comb-{serial}"), str::to_owned);
    let path = binding.directory.join(format!("comb-{serial}.json"));
    let value = record(id.clone());
    save(&path, &value, false)?;
    let tx = db.unchecked_transaction().runtime()?;
    tx.execute(
        "UPDATE dh_node SET ceiling=?1,used=?2 WHERE id=1",
        params![ceiling, serial],
    )
    .runtime()?;
    tx.execute(
        "INSERT INTO dh_ids VALUES('c',?1,?2,?3)",
        params![id, binding.slot, serial],
    )
    .runtime()?;
    tx.execute(
        "INSERT INTO dh_knowledge_roots(id,store,name,registration,binding) VALUES(?1,?2,?3,?4,?5)",
        params![
            id,
            name,
            label,
            path.to_str().ok_or_else(invalid)?,
            String::from_utf8(encode(&value)?).map_err(|e| invalid().with_source(e))?
        ],
    )
    .runtime()?;
    tx.commit().runtime()?;
    Ok(json!({"comb_id":id,"registration":path,"name":label}))
}

pub(crate) struct Installation {
    _lock: Lock,
    anchor: RefCell<Anchor>,
    pub(crate) mesh: Option<Arc<transport::Mesh>>,
    pub(crate) operator: bool,
}
impl Installation {
    pub(crate) fn slot(&self) -> i64 {
        self.anchor.borrow().binding.slot
    }
    pub(crate) fn admit(path: &Path, db: &mut Connection) -> Result<Option<Self>> {
        let Some(root) = path
            .parent()
            .filter(|dir| dir.file_name().is_some_and(|name| name == "runtime"))
            .and_then(Path::parent)
        else {
            return if has_evidence(db)? {
                Err(damaged())
            } else {
                Ok(None)
            };
        };
        if !enrollment_present(root)? {
            return if has_evidence(db)? {
                Err(damaged())
            } else {
                Ok(None)
            };
        }
        let binding: Binding = load(&pointer(root))?;
        let guard = exclusive(&binding.directory)?;
        let mut anchor = read(root)?;
        let mesh = anchor.validate(root, db)?;
        let roster = anchor.roster()?;
        let member = roster.member(binding.slot)?.clone();
        let mesh = (!anchor.paused).then(|| Arc::new(mesh));
        let dir = binding.directory.to_str().ok_or_else(invalid)?;
        register(db, &binding, &roster, &member)?;
        let (used, ceiling) = anchor.reserve()?;
        let tx = db.transaction().runtime()?;
        tx.execute("INSERT INTO dh_node(id,federation,slot,anchor,authority,revision,used,ceiling,operator)
            VALUES(1,?1,?2,?3,?4,?5,?6,?7,?8)
            ON CONFLICT(id) DO UPDATE SET revision=excluded.revision,used=excluded.used,ceiling=excluded.ceiling",
            params![binding.federation,binding.slot,dir,binding.authority,roster.revision,used,ceiling,member.operator]).runtime()?;
        super::directory::reconcile(&tx, &roster)?;
        tx.execute("UPDATE dh_peers SET connected=0 WHERE connected!=0", [])
            .runtime()?;
        tx.commit().runtime()?;
        backfill(db, &member)?;
        // A derivative must never direct a listing to the wrong binding.
        // Check both directions before allowing any reads or network startup.
        let inconsistent=db.query_row("
            SELECT EXISTS(SELECT 1 FROM agents a
               LEFT JOIN dh_retained r ON r.local=a.id
               LEFT JOIN dh_ids b ON b.local=a.id AND b.kind='a'
               WHERE b.issuer IS NOT ?1 OR r.issuer IS NOT ?1 OR r.serial IS NOT b.serial)
            OR EXISTS(SELECT 1 FROM dh_retained r LEFT JOIN agents a ON a.id=r.local WHERE a.id IS NULL)",
            [member.slot],|r|r.get::<_,bool>(0)).runtime()?;
        if inconsistent {
            return Err(damaged());
        }
        Ok(Some(Self {
            _lock: guard,
            operator: member.operator,
            anchor: RefCell::new(anchor),
            mesh,
        }))
    }
    // The supervisor has stopped the old links. The durable anchor leads
    // SQLite as it does on offline refresh. Admission repairs an interrupted
    // transition from the signed anchor before serving another request.
    pub(crate) fn install_update(
        &self,
        db: &Connection,
        signed: Signed,
    ) -> Result<Arc<transport::Mesh>> {
        let mut current = self.anchor.borrow_mut();
        if encode(&read(&current.binding.root)?)? != encode(&*current)? {
            return Err(damaged());
        }
        let mut next = current.clone();
        next.signed = signed;
        let list = next.roster()?;
        check_update(&current.roster()?, &list)?;
        let mesh = next.validate(&next.binding.root, db)?;
        next.store()?;
        *current = next;
        db.execute("UPDATE dh_node SET revision=?1 WHERE id=1", [list.revision])
            .runtime()?;
        super::directory::reconcile(db, &list)?;
        Ok(Arc::new(mesh))
    }
    pub(crate) fn ensure_capacity(&self, db: &Connection) -> Result<()> {
        let remaining: i64 = db
            .query_row("SELECT ceiling-used FROM dh_node WHERE id=1", [], |r| {
                r.get(0)
            })
            .runtime()?;
        if remaining < 65_536 {
            let (_, ceiling) = self.anchor.borrow_mut().reserve()?;
            db.execute("UPDATE dh_node SET ceiling=?1 WHERE id=1", [ceiling])
                .runtime()?;
        }
        Ok(())
    }
}
fn backfill(db: &mut Connection, member: &Member) -> Result<()> {
    if member.operator
        && db
            .query_row("SELECT EXISTS(SELECT 1 FROM agents)", [], |r| {
                r.get::<_, bool>(0)
            })
            .runtime()?
    {
        return Err(denied());
    }
    let Some(mut after) = db
        .query_row("SELECT scan_after FROM dh_node", [], |r| {
            r.get::<_, Option<String>>(0)
        })
        .runtime()?
    else {
        return Ok(());
    };
    loop {
        let tx = db.transaction().runtime()?;
        let page = tx
            .prepare("SELECT id FROM agents WHERE id>?1 ORDER BY id LIMIT 256")
            .runtime()?
            .query_map([&after], |r| r.get::<_, String>(0))
            .runtime()?
            .collect::<rusqlite::Result<Vec<_>>>()
            .runtime()?;
        if page.is_empty() {
            tx.execute("UPDATE dh_node SET scan_after=NULL", [])
                .runtime()?;
            tx.commit().runtime()?;
            break;
        }
        for key in page {
            tx.execute("UPDATE dh_node SET used=used+1 WHERE id=1", [])
                .runtime()?;
            tx.execute(
                "INSERT INTO dh_ids(kind,local,issuer,serial)
                SELECT 'a',?1,slot,used FROM dh_node",
                [&key],
            )
            .runtime()?;
            after = key;
        }
        tx.execute("UPDATE dh_node SET scan_after=?1", [&after])
            .runtime()?;
        tx.commit().runtime()?;
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn federation_identity_contract() {
    let binding = Binding {
        format: 1,
        trust: hive_input::compatibility::Mesh::TrustedMesh,
        federation: "0".repeat(32),
        slot: 1,
        authority: "fixture".into(),
        directory: "/fixture/identity".into(),
        root: "/fixture/root".into(),
        device: 123,
        inode: 456,
        runtime: "db".into(),
    };
    let record = Anchor {
        format: 1,
        binding: binding.clone(),
        ceiling: 123,
        paused: false,
        fenced: false,
        key: Key {
            format: 1,
            certificate: "fixture".into(),
            secret: "fixture".into(),
        },
        signed: Signed {
            format: 1,
            payload: "payload".into(),
            signature: "fixture".into(),
        },
    };
    crate::compatibility::contract("v3/federation_identity.json", &(binding, record));
}

#[cfg(all(test, feature = "comb"))]
#[test]
fn bridge_selection_preserves_wrapped_open_failures() {
    for (errno, code) in [
        (libc::EMFILE, "state_io"),
        (libc::ENFILE, "state_io"),
        (libc::EIO, "state_io"),
        (libc::ENOENT, "invalid_file"),
    ] {
        let error = comb_protocol::Error::opening_file(std::io::Error::from_raw_os_error(errno));
        assert_eq!(bridge_error(error).code(), code);
    }
}
