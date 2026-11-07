use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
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
    for part in path.ancestors() {
        let metadata = match fs::symlink_metadata(part) {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.to_string()),
        };
        let linked = metadata.file_type().is_symlink();
        #[cfg(windows)]
        let linked = {
            use std::os::windows::fs::MetadataExt;
            linked || metadata.file_attributes() & 0x400 != 0
        };
        if linked {
            return Err("hosted session paths cannot contain links".into());
        }
    }
    Ok(())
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
        fs::create_dir(&directory).map_err(|e| e.to_string())?;
        let lease = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(directory.join("host.lock"))
            .map_err(|e| e.to_string())?;
        lease.try_lock().map_err(|e| e.to_string())?;
        let endpoint = HostEndpoint {
            home: home.into(),
            socket: socket.into(),
        };
        fs::write(
            directory.join("endpoint.json"),
            serde_json::to_vec(&endpoint).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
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
        let path = directory(root, &session.host_id)?.join("host.lock");
        refuse_links(&path)?;
        let file = match OpenOptions::new().read(true).write(true).open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.to_string()),
        };
        match file.try_lock() {
            Ok(()) => Ok(false),
            Err(TryLockError::WouldBlock) => Ok(true),
            Err(TryLockError::Error(e)) => Err(e.to_string()),
        }
    }
    /// # Errors
    /// Rejects malformed endpoints, paths or identifiers.
    pub fn endpoint(root: &Path, session: &SessionRef) -> Result<HostEndpoint, String> {
        let path = directory(root, &session.host_id)?.join("endpoint.json");
        refuse_links(&path)?;
        let endpoint: HostEndpoint =
            serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        if !endpoint.home.is_absolute() || !endpoint.socket.is_absolute() {
            return Err("invalid hosted endpoint paths".into());
        }
        Ok(endpoint)
    }
}
