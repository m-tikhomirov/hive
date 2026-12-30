//! The file name and immutable bytes cross a link. Neither endpoint
//! accepts an attachment path or trusted file metadata from its peer.
use super::{Result, files};
use crate::federation::{
    denied,
    mail::{TRANSFER_LIMIT, Transfer, transfer_size},
};
use std::{
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

pub(in crate::runtime) struct Export {
    pub root: PathBuf,
    pub workspace: Option<PathBuf>,
    pub private: PathBuf,
    pub credentials: Vec<PathBuf>,
    pub configs: Vec<PathBuf>,
    pub paths: Vec<PathBuf>,
}

fn bad_source() -> crate::error::Error {
    crate::runtime::api::InputContext::Send.error(
        hive_input::Code::InvalidFile,
        "/attachments",
        "an unchanged regular file with one link at a canonical path in the authorized export root",
    )
}

fn source_error(e: crate::error::Error) -> crate::error::Error {
    if e.io_kind().is_some() && !e.is_input_path_error() {
        if e.code() == "state_io" {
            e
        } else {
            crate::error::Error::state_io("Cannot safely access Hive state.").with_source(e)
        }
    } else {
        bad_source().with_source(e)
    }
}
fn exact(path: &Path) -> Result<()> {
    let canonical = path.canonicalize().map_err(|e| denied().with_source(e))?;
    if canonical.as_os_str() != path.as_os_str()
        || path
            .components()
            .any(|part| part.as_os_str().as_encoded_bytes().starts_with(b"."))
    {
        return Err(denied());
    }
    Ok(())
}

impl Export {
    fn exclusions(&self) -> Result<(files::Exclusions, Vec<(u64, u64)>)> {
        let mut excluded = files::Exclusions::new(&self.private, &self.private)?;
        for file in &self.credentials {
            excluded.protect(file.parent().ok_or_else(denied)?)?;
            // Also protect the target directory of a configured credential symlink.
            match file.canonicalize() {
                Ok(path) => excluded.protect(path.parent().ok_or_else(denied)?)?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(denied().with_source(e)),
            }
        }
        let mut private_files = Vec::new();
        for p in &self.configs {
            match p.metadata() {
                Ok(m) => private_files.push((m.dev(), m.ino())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(denied().with_source(e)),
            }
        }
        Ok((excluded, private_files))
    }

    pub(in crate::runtime) fn capture(self) -> Result<(String, Vec<Transfer>)> {
        exact(&self.root)?;
        if !self.root.is_dir() || self.paths.is_empty() || self.paths.len() > super::MAX_FILES {
            return Err(denied());
        }
        let (excluded, private_files) = self.exclusions()?;
        if let Some(path) = &self.workspace {
            exact(path)?;
        }
        let mut left = TRANSFER_LIMIT;
        let mut files = Vec::new();
        for path in self.paths {
            if !path.starts_with(&self.root)
                || self
                    .workspace
                    .as_ref()
                    .is_some_and(|cwd| !path.starts_with(cwd))
            {
                return Err(denied());
            }
            exact(&path).map_err(source_error)?;
            let mut source = files::SourceFile::open(&path, &excluded).map_err(source_error)?;
            let meta = source
                .file
                .metadata()
                .map_err(|e| denied().with_source(e))?;
            if source.path.as_os_str() != path.as_os_str()
                || self.configs.contains(&path)
                || private_files.contains(&(meta.dev(), meta.ino()))
            {
                return Err(denied());
            }
            if meta.nlink() != 1 {
                return Err(bad_source());
            }
            if meta.len() > crate::convert::usize_u64(left) {
                return Err(crate::runtime::api::InputContext::Send.error(
                    hive_input::Code::OutOfRange,
                    "/attachments",
                    "at most 256 KiB total per remote message",
                ));
            }
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(denied)?;
            let mut bytes =
                vec![0; usize::try_from(meta.len()).map_err(|e| denied().with_source(e))?];
            source.file.read_exact(&mut bytes).map_err(|e| {
                if e.kind() == std::io::ErrorKind::UnexpectedEof {
                    bad_source().with_source(e)
                } else {
                    crate::error::Error::state_io_from(e)
                }
            })?;
            source.unchanged().map_err(source_error)?;
            if source
                .file
                .metadata()
                .map_err(|e| denied().with_source(e))?
                .nlink()
                != 1
            {
                return Err(denied());
            }
            left -= bytes.len();
            files.push(Transfer::capture(name.to_owned(), &bytes));
        }
        transfer_size(&files)?;
        Ok((
            self.root
                .into_os_string()
                .into_string()
                .map_err(|_| denied())?,
            files,
        ))
    }
}

#[test]
fn storage_failure_does_not_blame_the_supplied_attachment() {
    for (errno, code) in [
        (libc::EIO, "state_io"),
        (libc::EMFILE, "state_io"),
        (libc::ENOENT, "invalid_file"),
        (libc::ELOOP, "invalid_file"),
    ] {
        assert_eq!(
            source_error(denied().with_source(std::io::Error::from_raw_os_error(errno))).code(),
            code
        );
    }
}
