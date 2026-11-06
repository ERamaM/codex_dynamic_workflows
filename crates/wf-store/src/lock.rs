//! Kernel-owned exclusive run locks; process exit releases ownership.
use crate::{RunDir, StoreError, error::io_error};
use std::fs::{File, OpenOptions, TryLockError};

#[derive(Debug)]
pub struct RunLock {
    _file: File,
}

impl RunLock {
    /// # Errors
    /// Returns `AlreadyRunning` if another runner owns this execution.
    pub fn acquire(dir: &RunDir) -> Result<Self, StoreError> {
        let path = dir.path().join("runner.lock");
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
        Ok(Self { _file: file })
    }
}
