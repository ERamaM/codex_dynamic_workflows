//! Kernel-owned exclusive run locks; process exit releases ownership.
use crate::{RunDir, StoreError, error::io_error};
use std::fs::{File, OpenOptions, TryLockError};

#[derive(Debug)]
pub struct RunLock {
    file: File,
    dir: RunDir,
}

impl RunLock {
    /// # Errors
    /// Returns `AlreadyRunning` if another runner owns this execution.
    pub fn acquire(dir: &RunDir) -> Result<Self, StoreError> {
        Self::refuse_cleanup(dir)?;
        let path = dir.path().join("runner.lock");
        crate::refuse_links(&path)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|error| io_error(&path, error))?;
        file.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => StoreError::AlreadyRunning(dir.path().to_owned()),
            TryLockError::Error(error) => io_error(&path, error),
        })?;
        // Cleanup claims the run under this lease before releasing Windows' open
        // file handle for rename. Recheck after locking to close the acquisition race.
        let lock = Self {
            file,
            dir: dir.clone(),
        };
        Self::refuse_cleanup(dir)?;
        Ok(lock)
    }

    pub(crate) fn run_dir(&self) -> &RunDir {
        &self.dir
    }

    /// # Errors
    /// Reports a cleanup claim or an inaccessible marker path.
    pub fn refuse_cleanup(dir: &RunDir) -> Result<(), StoreError> {
        let marker = dir.path().join(".cleaning");
        match std::fs::symlink_metadata(&marker) {
            Ok(_) => Err(StoreError::InvalidPath(
                "run claimed for manual cleanup".into(),
            )),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io_error(&marker, e)),
        }
    }

    /// # Errors
    /// Reports an unreadable runner lock. This probe never creates a file.
    pub fn is_held(dir: &RunDir) -> Result<bool, StoreError> {
        let path = dir.path().join("runner.lock");
        crate::refuse_links(&path)?;
        let file = match OpenOptions::new().read(true).write(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(io_error(&path, error)),
        };
        match file.try_lock() {
            Ok(()) => file
                .unlock()
                .map(|()| false)
                .map_err(|error| io_error(&path, error)),
            Err(TryLockError::WouldBlock) => Ok(true),
            Err(TryLockError::Error(error)) => Err(io_error(&path, error)),
        }
    }
}
impl Drop for RunLock {
    fn drop(&mut self) {
        // On Unix a concurrently forked process can still have this file
        // description until exec. Unlock explicitly before closing our handle.
        let _ = self.file.unlock();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn dropping_owner_releases_lease_even_if_a_fork_still_has_the_handle() {
        let root = tempfile::tempdir().unwrap();
        let dir = RunDir::create(root.path(), "lease-drop").unwrap();
        let owner = RunLock::acquire(&dir).unwrap();
        let inherited = owner.file.try_clone().unwrap();
        assert!(RunLock::is_held(&dir).unwrap());
        drop(owner);
        assert!(!RunLock::is_held(&dir).unwrap());
        let next = RunLock::acquire(&dir).unwrap();
        drop(inherited);
        assert!(RunLock::is_held(&dir).unwrap());
        drop(next);
    }
}
