use super::model::State;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{Read, Write},
    path::{Path, PathBuf},
};

const MAX_STATE_BYTES: usize = 16 * 1024 * 1024;
const MAX_OPAQUE_BYTES: usize = 1024;

#[derive(Debug, Clone)]
pub(crate) struct Scope {
    directory: PathBuf,
}

impl Scope {
    pub(crate) fn open(
        root: &Path,
        owner: &str,
        project: &Path,
        session: &str,
    ) -> Result<Self, String> {
        if !root.is_absolute() {
            return Err("channel state root must be absolute".into());
        }
        if owner.is_empty() || owner.len() > MAX_OPAQUE_BYTES || owner.contains('\0') {
            return Err("invalid channel owner".into());
        }
        if session.is_empty() || session.len() > MAX_OPAQUE_BYTES || session.contains('\0') {
            return Err("invalid channel session".into());
        }
        if !project.is_absolute() {
            return Err("channel project must be absolute".into());
        }
        let root = ensure_root(root)?;
        let project = wf_store::canonicalize_display(project)
            .map_err(|error| format!("cannot canonicalize channel project: {error}"))?;
        if !project.is_dir() {
            return Err("channel project must be an existing directory".into());
        }
        let digest = scope_digest(owner, &project, session);
        let channels = root.join("channels");
        ensure_private_dir(&channels)?;
        let scopes = channels.join("scopes");
        ensure_private_dir(&scopes)?;
        let directory = scopes.join(digest);
        ensure_private_dir(&directory)?;
        Ok(Self { directory })
    }

    fn state_path(&self) -> PathBuf {
        self.directory.join("state.json")
    }

    fn lock_path(&self) -> PathBuf {
        self.directory.join("lock")
    }
}

fn ensure_root(root: &Path) -> Result<PathBuf, String> {
    if !root.try_exists().map_err(|error| error.to_string())? {
        fs::create_dir_all(root).map_err(|error| error.to_string())?;
    }
    let root = wf_store::canonicalize_display(root)
        .map_err(|error| format!("cannot canonicalize channel root: {error}"))?;
    if !root.is_dir() {
        return Err("channel state root must be a directory".into());
    }
    Ok(root)
}

fn scope_digest(owner: &str, project: &Path, session: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut hasher = Sha256::new();
    hasher.update(b"wf-watch-channels-scope-v1\0");
    let project = project.to_string_lossy();
    for bytes in [owner.as_bytes(), project.as_bytes(), session.as_bytes()] {
        let length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        hasher.update(length.to_le_bytes());
        hasher.update(bytes);
    }
    let mut encoded = String::with_capacity(64);
    for byte in hasher.finalize() {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 15)]));
    }
    encoded
}

fn refuse_links(path: &Path) -> Result<(), String> {
    wf_store::refuse_links(path).map_err(|error| error.to_string())
}

fn ensure_private_dir(path: &Path) -> Result<(), String> {
    refuse_links(path)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if wf_core::is_symlink_metadata(&metadata) || !metadata.is_dir() {
                return Err("channel storage path must be an unlinked directory".into());
            }
            set_private_dir_mode(path)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            create_private_dir(path)?;
            set_private_dir_mode(path)
        }
        Err(error) => Err(error.to_string()),
    }
}

fn create_private_dir(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    let result = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700).create(path)
    };
    #[cfg(not(unix))]
    let result = fs::create_dir(path);
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            refuse_links(path)?;
            let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
            if wf_core::is_symlink_metadata(&metadata) || !metadata.is_dir() {
                Err("channel storage path must be an unlinked directory".into())
            } else {
                Ok(())
            }
        }
        Err(error) => Err(error.to_string()),
    }
}

// Non-Unix platforms share the portable Result API despite no fallible permission call.
#[cfg_attr(not(unix), allow(clippy::unnecessary_wraps))]
fn set_private_dir_mode(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("cannot secure channel directory: {error}"))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

// Non-Unix platforms share the portable Result API despite no fallible permission call.
#[cfg_attr(not(unix), allow(clippy::unnecessary_wraps))]
fn set_private_file_mode(file: &File) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("cannot secure channel file: {error}"))?;
    }
    #[cfg(not(unix))]
    {
        let _ = file;
    }
    Ok(())
}

// Non-Unix platforms share the portable Result API despite no Unix mode check.
#[cfg_attr(not(unix), allow(clippy::unnecessary_wraps))]
fn check_private_file(metadata: &fs::Metadata) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode() & 0o7777;
        if mode & 0o077 != 0 || mode & 0o7000 != 0 {
            return Err("unsafe permissions on channel state file".into());
        }
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
    }
    Ok(())
}

fn check_not_hardlink(file: &File, label: &str) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if file.metadata().map_err(|error| error.to_string())?.nlink() > 1 {
            return Err(format!("{label} cannot be a hard link"));
        }
    }
    #[cfg(windows)]
    {
        if winapi_util::file::information(file)
            .map_err(|error| error.to_string())?
            .number_of_links()
            > 1
        {
            return Err(format!("{label} cannot be a hard link"));
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file, label);
    }
    Ok(())
}

#[derive(Debug)]
pub(crate) struct StoreLock {
    file: File,
}

impl StoreLock {
    pub(crate) fn acquire(scope: &Scope) -> Result<Self, String> {
        let path = scope.lock_path();
        refuse_links(&path)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|error| format!("cannot open channel lock: {error}"))?;
        let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
        if wf_core::is_symlink_metadata(&metadata) || !metadata.is_file() {
            return Err("channel lock must be an unlinked regular file".into());
        }
        check_not_hardlink(&file, "channel lock")?;
        set_private_file_mode(&file)?;
        let mut attempts = 0_u32;
        loop {
            match file.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if attempts < 50 => {
                    attempts = attempts.saturating_add(1);
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                Err(TryLockError::WouldBlock) => {
                    return Err("channel store is busy".into());
                }
                Err(TryLockError::Error(error)) => {
                    return Err(format!("cannot lock channel store: {error}"));
                }
            }
        }
        Ok(Self { file })
    }
}

impl Drop for StoreLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

pub(crate) fn load(scope: &Scope) -> Result<State, String> {
    let Some(bytes) = read_private_bounded(&scope.state_path(), MAX_STATE_BYTES)? else {
        return Ok(State::default());
    };
    let state: State = serde_json::from_slice(&bytes)
        .map_err(|error| format!("corrupt channel state: {error}"))?;
    state.validate()?;
    Ok(state)
}

pub(crate) fn save(scope: &Scope, state: &State) -> Result<(), String> {
    let bytes = serde_json::to_vec(state).map_err(|error| error.to_string())?;
    if bytes.len() > MAX_STATE_BYTES {
        return Err("channel state exceeds its byte bound".into());
    }
    write_private_atomic_replace(&scope.state_path(), &bytes)
}

fn read_private_bounded(path: &Path, max: usize) -> Result<Option<Vec<u8>>, String> {
    refuse_links(path)?;
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("cannot inspect channel state: {error}")),
    };
    if wf_core::is_symlink_metadata(&metadata) || !metadata.is_file() {
        return Err("channel state must be an unlinked regular file".into());
    }
    check_private_file(&metadata)?;
    let max_u64 = u64::try_from(max).map_err(|error| error.to_string())?;
    if metadata.len() > max_u64 {
        return Err("channel state exceeds its byte bound".into());
    }
    let file = File::open(path).map_err(|error| format!("cannot open channel state: {error}"))?;
    check_not_hardlink(&file, "channel state file")?;
    let mut bytes = Vec::new();
    let mut limited = file.take(max_u64 + 1);
    limited
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read channel state: {error}"))?;
    if bytes.len() > max {
        return Err("channel state exceeds its byte bound".into());
    }
    Ok(Some(bytes))
}

fn write_private_atomic_replace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    refuse_links(path)?;
    if let Ok(metadata) = fs::symlink_metadata(path)
        && (wf_core::is_symlink_metadata(&metadata) || !metadata.is_file())
    {
        return Err("channel state must be an unlinked regular file".into());
    }
    let parent = path
        .parent()
        .ok_or_else(|| "channel state file has no parent".to_owned())?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| format!("cannot create channel temp file: {error}"))?;
    temp.write_all(bytes)
        .map_err(|error| format!("cannot write channel temp file: {error}"))?;
    temp.flush()
        .map_err(|error| format!("cannot flush channel temp file: {error}"))?;
    set_private_file_mode(temp.as_file())?;
    temp.as_file()
        .sync_all()
        .map_err(|error| format!("cannot sync channel temp file: {error}"))?;
    temp.persist(path)
        .map_err(|error| format!("cannot persist channel state: {}", error.error))?;
    sync_dir(parent)
}

// Windows has no directory fsync handle but shares the portable Result API.
#[cfg_attr(not(unix), allow(clippy::unnecessary_wraps))]
fn sync_dir(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        let dir = File::open(path)
            .map_err(|error| format!("cannot open channel directory for sync: {error}"))?;
        dir.sync_all()
            .map_err(|error| format!("cannot sync channel directory: {error}"))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}
