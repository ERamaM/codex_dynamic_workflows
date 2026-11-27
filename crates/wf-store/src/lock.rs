//! Kernel-owned exclusive run locks; process exit releases ownership.
use crate::{RunDir, StoreError, error::io_error};
use std::fs::{File, OpenOptions, TryLockError};

#[derive(Debug)]
pub struct RunLock {
    _file: File,
    dir: RunDir,
}

impl RunLock {
    /// # Errors
    /// Returns `AlreadyRunning` if another runner owns this execution.
    pub fn acquire(dir: &RunDir) -> Result<Self, StoreError> {
        refuse_cleanup(dir)?;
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
        refuse_cleanup(dir)?;
        Ok(Self {
            _file: file,
            dir: dir.clone(),
        })
    }

    pub(crate) fn run_dir(&self) -> &RunDir {
        &self.dir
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
            Ok(()) => Ok(false),
            Err(TryLockError::WouldBlock) => Ok(true),
            Err(TryLockError::Error(error)) => Err(io_error(&path, error)),
        }
    }
}
fn refuse_cleanup(dir: &RunDir) -> Result<(), StoreError> {
    let marker = dir.path().join(".cleaning");
    match std::fs::symlink_metadata(&marker) {
        Ok(_) => Err(StoreError::InvalidPath(
            "run claimed for manual cleanup".into(),
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io_error(&marker, e)),
    }
}
