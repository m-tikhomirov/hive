//! Optional local service enrollment for a Hive export. These records stay
//! outside the knowledge directory and are never part of the service wire.
use super::auth::Connection;
use crate::{
    Error, Result,
    values::{CombId, CredentialId},
};
use serde::{Deserialize, Serialize};
use std::{
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

pub const ENV: &str = "COMB_HIVE_EXPORT";
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub format: u32,
    pub export: String,
    pub root: PathBuf,
    pub device: u64,
    pub inode: u64,
    pub store: CombId,
    pub bridge: CredentialId,
    pub credential_file: PathBuf,
    pub socket: PathBuf,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Generation {
    #[serde(deserialize_with = "hive_input::decode::object")]
    binding: Binding,
    pid: u32,
    birth: (u64, u64),
}
fn private(path: &Path) -> Result<()> {
    let parent = path.parent().ok_or_else(Error::forbidden)?;
    let meta = parent.symlink_metadata()?;
    if !path.is_absolute()
        || !meta.is_dir()
        || meta.mode() & 0o077 != 0
        || meta.uid() != rustix::process::geteuid().as_raw()
        || path.canonicalize()?.as_os_str() != path.as_os_str()
    {
        return Err(Error::forbidden());
    }
    Ok(())
}
fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    private(path)?;
    Ok(hive_input::decode::from_slice(&crate::fs::read(
        path, 32768,
    )?)?)
}
impl Binding {
    pub fn read(path: &Path) -> Result<Self> {
        let binding: Self = read(path)?;
        if binding.format != 1 || path.starts_with(&binding.root) {
            return Err(Error::forbidden());
        }
        Ok(binding)
    }
    pub fn connection(&self) -> Result<Connection> {
        let meta = self.root.symlink_metadata()?;
        if !meta.is_dir()
            || self.root.canonicalize()?.as_os_str() != self.root.as_os_str()
            || (meta.dev(), meta.ino()) != (self.device, self.inode)
        {
            return Err(Error::forbidden());
        }
        let c = Connection::read(&self.credential_file)?;
        if c.socket != self.socket
            || c.credential.comb_id != self.store
            || c.credential.id != self.bridge
        {
            return Err(Error::forbidden());
        }
        Ok(c)
    }
    pub fn generation(&self) -> Result<Generation> {
        let pid = std::process::id();
        Ok(Generation {
            binding: self.clone(),
            pid,
            birth: birth(pid)?,
        })
    }
    pub fn check_peer(&self, path: &Path, pid: u32) -> Result<()> {
        let generation: Generation = read(&path.with_extension("generation"))?;
        if generation.binding != *self || generation.pid != pid || generation.birth != birth(pid)? {
            return Err(Error::forbidden());
        }
        Ok(())
    }
}
#[cfg(target_os = "linux")]
fn birth(pid: u32) -> Result<(u64, u64)> {
    let stat = std::fs::read(format!("/proc/{pid}/stat"))?;
    let rest = stat
        .rsplit(|&c| c == b')')
        .next()
        .ok_or_else(Error::forbidden)?;
    let ticks = std::str::from_utf8(rest)
        .ok()
        .and_then(|s| s.split_ascii_whitespace().nth(19))
        .and_then(|s| s.parse().ok())
        .ok_or_else(Error::forbidden)?;
    // A PID and tick count can repeat across reboots.
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
    let uuid = uuid::Uuid::parse_str(boot.trim()).map_err(|e| Error::forbidden().caused_by(e))?;
    Ok((ticks, uuid.as_u64_pair().0))
}
#[cfg(target_os = "macos")]
fn birth(pid: u32) -> Result<(u64, u64)> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let len = i32::try_from(std::mem::size_of::<libc::proc_bsdinfo>())
        .map_err(|e| Error::forbidden().caused_by(e))?;
    let pid = i32::try_from(pid).map_err(|e| Error::forbidden().caused_by(e))?;
    // SAFETY: output points at a properly sized and aligned proc_bsdinfo.
    let read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            len,
        )
    };
    if read != len {
        return Err(Error::forbidden().caused_by(std::io::Error::last_os_error()));
    }
    // SAFETY: the complete structure was returned.
    let info = unsafe { info.assume_init() };
    Ok((info.pbi_start_tvsec, info.pbi_start_tvusec))
}
