use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRef {
    pub thread_id: String,
    pub host_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostEndpoint {
    pub home: PathBuf,
    pub socket: PathBuf,
}
#[derive(Debug)]
pub struct SessionHost {
    directory: PathBuf,
    _lease: File,
}

fn directory(root: &Path, id: &str) -> Result<PathBuf, String> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("invalid hosted session id".into());
    }
    Ok(root.join("sessions").join(id))
}
pub(crate) fn refuse_links(path: &Path) -> Result<(), String> {
    wf_store::refuse_links(path).map_err(|error| error.to_string())
}

fn publish_lease(directory: &Path, endpoint: &HostEndpoint) -> Result<File, String> {
    let mut file = tempfile::NamedTempFile::new_in(directory).map_err(|error| error.to_string())?;
    let bytes = serde_json::to_vec(endpoint).map_err(|error| error.to_string())?;
    file.write_all(&bytes)
        .and_then(|()| file.as_file().sync_all())
        .map_err(|error| error.to_string())?;
    file.persist_noclobber(directory.join("endpoint.json"))
        .map_err(|error| error.to_string())?;
    let lease = tempfile::NamedTempFile::new_in(directory).map_err(|error| error.to_string())?;
    lease
        .as_file()
        .try_lock()
        .map_err(|error| error.to_string())?;
    lease
        .persist_noclobber(directory.join("host.lock"))
        .map_err(|error| error.to_string())
}
impl SessionHost {
    /// Lease lifetime is the launcher/frontend lifetime, independent of daemon
    /// unload delays and recycled process identifiers.
    /// # Errors
    /// Rejects existing hosts, invalid ids, links and inaccessible storage.
    pub fn claim(root: &Path, id: &str, home: &Path, socket: &Path) -> Result<Self, String> {
        if !home.is_absolute() || !socket.is_absolute() || !home.is_dir() {
            return Err("absolute existing Codex home and absolute socket required".into());
        }
        let directory = directory(root, id)?;
        refuse_links(&directory)?;
        let parent = directory.parent().ok_or("host has no parent")?;
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        create_host_dir(&directory).map_err(|e| e.to_string())?;
        let endpoint = HostEndpoint {
            home: home.into(),
            socket: socket.into(),
        };
        let lease = match publish_lease(&directory, &endpoint) {
            Ok(lease) => lease,
            Err(error) => {
                let _ = fs::remove_file(directory.join("endpoint.json"));
                let _ = fs::remove_dir(&directory);
                return Err(error);
            }
        };
        Ok(Self {
            directory,
            _lease: lease,
        })
    }
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.directory
    }
    /// # Errors
    /// Rejects invalid ids, linked storage or inaccessible lease files.
    pub fn is_alive(root: &Path, session: &SessionRef) -> Result<bool, String> {
        Self::lease(root, session)?.is_held()
    }

    pub(crate) fn lease(
        root: &Path,
        session: &SessionRef,
    ) -> Result<wf_core::SessionLease, String> {
        let path = directory(root, &session.host_id)?.join("host.lock");
        refuse_links(&path)?;
        std::path::absolute(path)
            .map(wf_core::SessionLease::new)
            .map_err(|error| error.to_string())
    }

    /// # Errors
    /// Rejects malformed endpoints, paths or identifiers.
    pub fn endpoint(root: &Path, session: &SessionRef) -> Result<HostEndpoint, String> {
        Self::read_endpoint(root, session).map_err(|error| error.to_string())
    }

    pub(crate) fn read_endpoint(
        root: &Path,
        session: &SessionRef,
    ) -> std::io::Result<HostEndpoint> {
        use std::io::{Error, ErrorKind};
        let path = directory(root, &session.host_id)
            .map_err(Error::other)?
            .join("endpoint.json");
        refuse_links(&path).map_err(Error::other)?;
        let endpoint: HostEndpoint = serde_json::from_slice(&fs::read(path)?)
            .map_err(|error| Error::new(ErrorKind::InvalidData, error))?;
        if !endpoint.home.is_absolute() || !endpoint.socket.is_absolute() {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "invalid hosted endpoint paths",
            ));
        }
        Ok(endpoint)
    }
}

fn create_host_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    fs::create_dir(path)
}
