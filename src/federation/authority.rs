//! One offline signing authority. Only public records go to peers.
use super::{
    B64, Deserialize, Lock, Path, PathBuf, Result, Serialize, SocketAddr, Value, binary, damaged,
    encode, enrollment, id, invalid, json, load, parse_record, save,
};
use crate::cli::federation_input as input;
use base64::Engine as _;
use hive_input::Code;
use ring::{
    rand::SystemRandom,
    signature::{self, Ed25519KeyPair, KeyPair as _},
};
use std::collections::HashSet;

#[derive(clap::Subcommand)]
pub(crate) enum Command {
    /// Create a single offline authority in a private directory.
    Init {
        /// Private offline membership ledger directory.
        #[arg(long)]
        authority: PathBuf,
    },
    /// Generate an installation key outside Hive state and print its public certificate.
    Keygen {
        /// Dedicated installation key directory outside the state root.
        #[arg(long)]
        identity: PathBuf,
    },
    /// Register a certificate and address. Retired slots are never reused.
    Admit {
        /// Private offline membership ledger directory.
        #[arg(long)]
        authority: PathBuf,
        /// Unique node name of 1 to 63 ASCII letters, digits or hyphens.
        #[arg(long,value_parser=id::alias)]
        alias: String,
        /// Reachable IP address and nonzero port on the private network.
        #[arg(long)]
        address: SocketAddr,
        /// Public certificate returned by keygen on this installation.
        #[arg(long,value_parser=clap::builder::NonEmptyStringValueParser::new())]
        certificate: String,
        /// Reserve this slot for external control only. It cannot host agents.
        #[arg(long)]
        operator: bool,
    },
    /// Rename a node, change its address or rotate its key.
    #[command(group(clap::ArgGroup::new("change").args(["alias","address","certificate"]).required(true).multiple(true)))]
    Update {
        /// Private offline membership ledger directory.
        #[arg(long)]
        authority: PathBuf,
        /// Assigned node slot from the signed roster.
        #[arg(long,value_parser=clap::value_parser!(i64).range(1..=96))]
        slot: i64,
        /// Reachable IP address and nonzero port on the private network.
        #[arg(long)]
        address: Option<SocketAddr>,
        /// Replacement display alias. Stable references retain the numeric slot.
        #[arg(long,value_parser=id::alias)]
        alias: Option<String>,
        /// Public certificate returned by keygen on this installation.
        #[arg(long,value_parser=clap::builder::NonEmptyStringValueParser::new())]
        certificate: Option<String>,
    },
    /// Permanently retire a slot in the signed membership list.
    Retire {
        /// Private offline membership ledger directory.
        #[arg(long)]
        authority: PathBuf,
        /// Assigned node slot from the signed roster.
        #[arg(long,value_parser=clap::value_parser!(i64).range(1..=96))]
        slot: i64,
    },
    /// Export the current signed public roster.
    Roster {
        /// Private offline membership ledger directory.
        #[arg(long)]
        authority: PathBuf,
        /// New file for the signed public roster.
        #[arg(long)]
        out: PathBuf,
    },
    /// Bind a stopped state root to its installation key and trusted authority.
    Join {
        /// Dedicated installation key directory outside the state root.
        #[arg(long)]
        identity: PathBuf,
        /// Path to a signed roster exported by the offline authority.
        #[arg(long)]
        roster: PathBuf,
        /// Independently verified authority key printed by init.
        #[arg(long,value_parser=clap::builder::NonEmptyStringValueParser::new())]
        authority_key: String,
    },
    /// Install a signed roster on a stopped node, optionally with a fresh key.
    Refresh {
        /// Path to a signed roster exported by the offline authority.
        #[arg(long)]
        roster: PathBuf,
        /// Directory created by keygen under the current identity for key rotation.
        #[arg(long)]
        new_key: Option<PathBuf>,
    },
    /// Register one local Comb and its dedicated non-reviewer bridge while stopped.
    #[cfg(feature = "comb")]
    ExportComb {
        /// Absolute canonical path to the local Comb root.
        #[arg(long)]
        knowledge_root: PathBuf,
        /// Absolute path to the dedicated non-reviewer bridge credential.
        #[arg(long)]
        credential_file: PathBuf,
    },
    /// Permanently retire an exported Comb ID.
    RetireComb {
        /// Qualified Comb ID issued by this installation.
        #[arg(long,value_parser=id::comb)]
        comb_id: String,
    },
    /// Share one local agent with a peer or withdraw that grant while stopped.
    Export {
        /// Qualified ID of a local agent from the agent directory.
        #[arg(long,value_parser=id::export_agent)]
        agent: String,
        /// Alias of the peer entitled to discover and contact this agent.
        #[arg(long,value_parser=id::alias)]
        to: String,
        /// Remove this export and its messaging rights.
        #[arg(long)]
        withdraw: bool,
    },
    /// Skip an outstanding stream head by its qualified message ID while stopped.
    Skip {
        /// Origin-issued ID of the oldest pending message on this stream.
        #[arg(long,value_parser=id::message)]
        message: String,
    },
    /// Translate one historical local UUID into a qualified local agent ID.
    Lookup {
        /// Local agent UUID from this installation.
        #[arg(long)]
        agent: uuid::Uuid,
    },
    /// Disable networking without losing local bindings.
    Pause,
    /// Resume networking on the next daemon start.
    Resume,
    /// Fence a stopped installation permanently before offline recovery.
    Fence,
    /// Verify enrollment and report the local identity.
    Doctor,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Member {
    pub slot: i64,
    pub generation: u32,
    pub alias: String,
    pub address: SocketAddr,
    pub certificate: String,
    pub operator: bool,
    pub retired: bool,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Roster {
    pub format: u32,
    trust: hive_input::compatibility::Mesh,
    pub federation: String,
    pub revision: i64,
    #[serde(deserialize_with = "hive_input::decode::objects")]
    pub members: Vec<Member>,
}
impl Roster {
    pub fn member(&self, slot: i64) -> Result<&Member> {
        self.members
            .iter()
            .find(|m| m.slot == slot && !m.retired)
            .ok_or_else(invalid)
    }
    fn validate(&self) -> Result<()> {
        if self.format != 1
            || !id::valid_network(&self.federation)
            || self.revision < 1
            || self.members.len() > 96
        {
            return Err(invalid());
        }
        let mut names = HashSet::new();
        let mut addresses = HashSet::new();
        let mut keys = HashSet::new();
        for (i, m) in self.members.iter().enumerate() {
            if usize::try_from(m.slot) != Ok(i + 1)
                || m.generation == 0
                || !id::valid_alias(&m.alias)
                || !valid_address(&m.address)
                || !keys.insert(super::transport::public_key(&m.certificate)?)
                || (!m.retired && (!names.insert(&m.alias) || !addresses.insert(m.address)))
            {
                return Err(invalid());
            }
        }
        Ok(())
    }
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct Signed {
    pub format: u32,
    pub payload: String,
    pub signature: String,
}

fn framed(bytes: &[u8]) -> Result<Vec<u8>> {
    let n = u64::try_from(bytes.len()).map_err(|e| invalid().with_source(e))?;
    Ok([b"hive-roster-v1".as_slice(), &n.to_be_bytes(), bytes].concat())
}
impl Signed {
    pub(super) fn verify(&self, key: &str) -> Result<Roster> {
        Self::authenticated_roster(&self.authenticate(key)?)
    }
    pub(super) fn authenticate(&self, key: &str) -> Result<Vec<u8>> {
        if self.format != 1 {
            return Err(damaged());
        }
        let payload = binary(&self.payload)?;
        signature::UnparsedPublicKey::new(&signature::ED25519, binary(key)?)
            .verify(&framed(&payload)?, &binary(&self.signature)?)
            .map_err(|_| damaged())?;
        Ok(payload)
    }
    pub(super) fn authenticated_roster(payload: &[u8]) -> Result<Roster> {
        let roster: Roster = parse_record(payload)?;
        roster.validate()?;
        Ok(roster)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    format: u32,
    key: String,
    #[serde(deserialize_with = "hive_input::decode::object")]
    roster: Roster,
    spent: Vec<String>,
}
impl Ledger {
    fn signing_key(&self) -> Result<Ed25519KeyPair> {
        Ed25519KeyPair::from_pkcs8(&binary(&self.key)?).map_err(|_| damaged())
    }
    fn sign(&self) -> Result<Signed> {
        self.roster.validate()?;
        let bytes = encode(&self.roster)?;
        let signature = self.signing_key()?.sign(&framed(&bytes)?);
        Ok(Signed {
            format: 1,
            payload: B64.encode(bytes),
            signature: B64.encode(signature),
        })
    }
    fn commit(&self, path: &Path, replace: bool) -> Result<Value> {
        let signed = self.sign()?;
        if encode(&signed)?.len() > 160 * 1024 {
            return Err(invalid());
        }
        let public = B64.encode(self.signing_key()?.public_key().as_ref());
        save(path, self, replace)?;
        Ok(
            json!({"authority_key":public,"federation":self.roster.federation,
            "revision":self.roster.revision,"slots":self.roster.members.len()}),
        )
    }
    fn conflicts(&self, command: &'static str) -> Result<()> {
        let mut names = HashSet::new();
        let mut addresses = HashSet::new();
        let mut keys = HashSet::new();
        for m in &self.roster.members {
            let key = super::transport::public_key(&m.certificate)?;
            if self.spent.contains(&key) || !keys.insert(key) {
                return Err(input(
                    command,
                    "--certificate",
                    Code::InvalidValue,
                    "a new public certificate never used by this authority",
                ));
            }
            if !m.retired && !names.insert(&m.alias) {
                return Err(input(
                    command,
                    "--alias",
                    Code::InvalidValue,
                    "an alias not in use by another active member",
                ));
            }
            if !m.retired && !addresses.insert(m.address) {
                return Err(input(
                    command,
                    "--address",
                    Code::InvalidValue,
                    "an address not in use by another active member",
                ));
            }
        }
        Ok(())
    }
    fn change(&mut self, cmd: &Command) -> Result<()> {
        let members = &mut self.roster.members;
        match cmd {
            Command::Admit {
                alias,
                address,
                certificate,
                operator,
                ..
            } => {
                super::transport::validate_certificate(certificate)?;
                members.push(Member {
                    slot: i64::try_from(members.len() + 1).map_err(|e| invalid().with_source(e))?,
                    generation: 1,
                    alias: alias.clone(),
                    address: *address,
                    certificate: certificate.clone(),
                    operator: *operator,
                    retired: false,
                });
            }
            Command::Retire { slot, .. } | Command::Update { slot, .. } => {
                let m = members
                    .iter_mut()
                    .find(|m| m.slot == *slot && !m.retired)
                    .ok_or_else(|| {
                        input(
                            cmd.ledger_command(),
                            "--slot",
                            Code::InvalidValue,
                            "a slot assigned to an active member",
                        )
                    })?;
                if let Command::Update {
                    alias,
                    address,
                    certificate,
                    ..
                } = cmd
                {
                    if alias.is_none() && address.is_none() && certificate.is_none() {
                        return Err(invalid());
                    }
                    if let Some(name) = alias {
                        m.alias.clone_from(name);
                    }
                    if let Some(a) = address {
                        m.address = *a;
                    }
                    if let Some(c) = certificate {
                        super::transport::validate_certificate(c)?;
                        m.generation = m.generation.checked_add(1).ok_or_else(damaged)?;
                        self.spent
                            .push(super::transport::public_key(&m.certificate)?);
                        m.certificate.clone_from(c);
                    }
                } else {
                    m.retired = true;
                }
            }
            _ => return Err(invalid()),
        }
        self.conflicts(cmd.ledger_command())?;
        self.roster.revision = self.roster.revision.checked_add(1).ok_or_else(damaged)?;
        Ok(())
    }
}

fn authority(cmd: &Command, dir: &Path) -> Result<(Lock, PathBuf)> {
    let bad = || {
        input(
            cmd.ledger_command(),
            "--authority",
            Code::InvalidPath,
            "the private authority directory created by federation init",
        )
    };
    let dir = super::directory_argument(dir, bad)?;
    let path = dir.join("authority.json");
    for (name, folder) in [
        (dir.clone(), true),
        (path.clone(), false),
        (dir.join("lock"), false),
    ] {
        super::state::check_path(&name, folder).map_err(|e| super::selected_path(e, bad))?;
    }
    let lock = Lock::acquire_existing(&dir.join("lock"))?;
    Ok((lock, path))
}
#[cfg(feature = "comb")]
fn comb_paths(root: &Path, credential: &Path) -> Result<()> {
    let bad = || {
        input(
            "federation export-comb",
            "--knowledge-root",
            Code::InvalidPath,
            "an absolute canonical path to a local Comb root",
        )
    };
    if !credential.is_absolute() {
        return Err(input(
            "federation export-comb",
            "--credential-file",
            Code::InvalidPath,
            "an absolute path to the dedicated Comb bridge credential",
        ));
    }
    if !root.is_absolute()
        || root
            .canonicalize()
            .map_err(|e| super::path_error(e, bad))?
            .as_os_str()
            != root.as_os_str()
        || !root
            .symlink_metadata()
            .map_err(|e| super::path_error(e, bad))?
            .is_dir()
    {
        return Err(bad());
    }
    Ok(())
}
fn valid_address(a: &SocketAddr) -> bool {
    let ip = a.ip().to_canonical();
    a.port() != 0
        && !ip.is_unspecified()
        && !ip.is_multicast()
        && !matches!(ip, std::net::IpAddr::V4(ip) if ip.is_broadcast())
}

impl Command {
    pub(crate) fn offline(&self) -> bool {
        matches!(
            self,
            Self::Init { .. }
                | Self::Keygen { .. }
                | Self::Admit { .. }
                | Self::Update { .. }
                | Self::Retire { .. }
                | Self::Roster { .. }
        )
    }
    fn ledger_command(&self) -> &'static str {
        match self {
            Self::Update { .. } => "federation update",
            Self::Admit { .. } => "federation admit",
            Self::Retire { .. } => "federation retire",
            _ => "federation roster",
        }
    }
    fn validate(&self) -> Result<()> {
        let (command, address, cert) = match self {
            #[cfg(feature = "comb")]
            Self::ExportComb {
                knowledge_root,
                credential_file,
            } => return comb_paths(knowledge_root, credential_file),
            Self::Admit {
                address,
                certificate,
                ..
            } => ("federation admit", Some(address), Some(certificate)),
            Self::Update {
                address,
                alias,
                certificate,
                ..
            } => {
                if address.is_none() && alias.is_none() && certificate.is_none() {
                    return Err(input(
                        "federation update",
                        "--alias",
                        Code::MissingArgument,
                        "provide --alias, --address or --certificate",
                    ));
                }
                ("federation update", address.as_ref(), certificate.as_ref())
            }
            Self::Join { authority_key, .. } => {
                if !B64.decode(authority_key).is_ok_and(|key| key.len() == 32) {
                    return Err(input(
                        "federation join",
                        "--authority-key",
                        Code::InvalidValue,
                        "the Base64-encoded 32-byte authority key from federation init",
                    ));
                }
                return Ok(());
            }
            _ => return Ok(()),
        };
        if address.is_some_and(|addr| !valid_address(addr)) {
            return Err(input(
                command,
                "--address",
                Code::InvalidValue,
                "a specific unicast IP address and a port from 1 to 65535",
            ));
        }
        if let Some(cert) = cert {
            super::transport::validate_certificate(cert).map_err(|e| {
                input(
                    command,
                    "--certificate",
                    Code::InvalidValue,
                    "the public certificate from federation keygen",
                )
                .with_source(e)
            })?;
        }
        Ok(())
    }
}

fn destination(path: &Path) -> Result<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let bad = || {
        input(
            "federation roster",
            "--out",
            Code::InvalidPath,
            "a new file in an existing private directory",
        )
    };
    if matches!(
        path.as_os_str()
            .as_encoded_bytes()
            .rsplit(|b| *b == b'/')
            .next(),
        None | Some(b"" | b"." | b"..")
    ) {
        return Err(bad());
    }
    let path = std::path::absolute(path).map_err(|e| super::path_error(e, bad))?;
    let parent = path.parent().ok_or_else(bad)?;
    let meta = parent
        .symlink_metadata()
        .map_err(|e| super::path_error(e, bad))?;
    if !meta.is_dir()
        || !hive_setup_support::directories::owned(
            meta.uid(),
            meta.mode(),
            crate::os::effective_uid(),
        )
    {
        return Err(bad());
    }
    match path.symlink_metadata() {
        Ok(_) => Err(bad()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(path),
        Err(e) => Err(super::path_error(e, bad)),
    }
}

fn new_directory(dir: &Path, command: &'static str, field: &'static str) -> Result<PathBuf> {
    super::directory_argument(dir, || {
        input(
            command,
            field,
            Code::InvalidPath,
            "a new or empty private directory",
        )
    })
}

pub(super) fn command(root: &Path, cmd: &Command) -> Result<Value> {
    cmd.validate()?;
    match cmd {
        Command::Init { authority: dir } => {
            let dir = new_directory(dir, "federation init", "--authority")?;
            let _guard = super::prepare_private(&dir, "federation init", "--authority")?;
            let path = dir.join("authority.json");
            if path.try_exists().map_err(super::Error::state_io_from)? {
                return Err(invalid());
            }
            let key =
                Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).map_err(|_| damaged())?;
            Ledger {
                format: 1,
                key: B64.encode(key.as_ref()),
                spent: Vec::new(),
                roster: Roster {
                    format: 1,
                    trust: hive_input::compatibility::Mesh::TrustedMesh,
                    federation: {
                        let bytes: [u8; 16] = ring::rand::generate(&SystemRandom::new())
                            .map_err(|_| damaged())?
                            .expose();
                        uuid::Uuid::from_bytes(bytes).simple().to_string()
                    },
                    revision: 1,
                    members: vec![],
                },
            }
            .commit(&path, false)
        }
        Command::Roster {
            authority: dir,
            out,
        } => {
            let out = destination(out)?;
            let (_guard, path) = authority(cmd, dir)?;
            let ledger: Ledger = load(&path)?;
            save(&out, &ledger.sign()?, false)?;
            Ok(json!({"federation":ledger.roster.federation,"revision":ledger.roster.revision}))
        }
        Command::Admit { authority: dir, .. }
        | Command::Update { authority: dir, .. }
        | Command::Retire { authority: dir, .. } => {
            let (_guard, path) = authority(cmd, dir)?;
            let mut ledger: Ledger = load(&path)?;
            ledger.roster.validate()?;
            ledger.change(cmd)?;
            ledger.commit(&path, true)
        }
        Command::Keygen { identity } => {
            enrollment::keygen(&new_directory(identity, "federation keygen", "--identity")?)
        }
        _ => enrollment::manage(root, cmd),
    }
}

#[cfg(test)]
#[test]
fn federation_authority_contract() {
    let owned = Ledger {
        format: 1,
        key: "fixture".into(),
        spent: vec![],
        roster: Roster {
            format: 1,
            trust: hive_input::compatibility::Mesh::TrustedMesh,
            federation: "0".repeat(32),
            revision: 1,
            members: vec![],
        },
    };
    crate::compatibility::contract("v3/federation_authority.json", &owned);
}
#[cfg(test)]
#[test]
fn federation_roster_contract() {
    let roster = Roster {
        format: 1,
        trust: hive_input::compatibility::Mesh::TrustedMesh,
        federation: "1".repeat(32),
        revision: 2,
        members: vec![Member {
            slot: 1,
            generation: 1,
            alias: "worker".into(),
            address: "127.0.0.1:8999".parse().unwrap(),
            certificate: "fixture".into(),
            operator: false,
            retired: false,
        }],
    };
    let mut preliminary = serde_json::to_value(&roster).unwrap();
    preliminary.as_object_mut().unwrap().remove("trust");
    assert!(Signed::authenticated_roster(&encode(&preliminary).unwrap()).is_err());
    let payload = encode(&roster).unwrap();
    let record = Signed {
        format: 1,
        payload: B64.encode(&payload),
        signature: "fixture".into(),
    };
    crate::compatibility::contract(
        "v3/federation_roster.json",
        &(roster, record, B64.encode(framed(&payload).unwrap())),
    );
}

#[test]
fn unauthenticated_payload_cannot_claim_a_newer_format() {
    let pair = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let pair = Ed25519KeyPair::from_pkcs8(pair.as_ref()).unwrap();
    let key = B64.encode(pair.public_key().as_ref());
    let bytes = br#"{"format":2}"#;
    let mut signed = Signed {
        format: 1,
        payload: B64.encode(bytes),
        signature: B64.encode([0; 64]),
    };
    assert!(signed.authenticate(&key).is_err());
    signed.signature = B64.encode(pair.sign(&framed(bytes).unwrap()).as_ref());
    let authenticated = signed.authenticate(&key).unwrap();
    assert!(
        matches!(Signed::authenticated_roster(&authenticated),Err(e) if e.code()=="newer_format")
    );
}
