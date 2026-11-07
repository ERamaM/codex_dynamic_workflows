//! Kernel leases for native MCP processes that must not be replaced in place.
use super::install::{read_file, safe_dir};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    path::Path,
};
#[derive(Debug)]
pub struct ActivityLease {
    _file: File,
}
impl ActivityLease {
    /// # Errors
    /// Refuses linked storage, concurrent installation or inaccessible kernel locks.
    pub fn claim(root: &Path) -> Result<Self, String> {
        safe_dir(root)?;
        let gate = root.join("install.lock");
        read_file(&gate)?;
        let gate = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(gate)
            .map_err(|e| e.to_string())?;
        gate.try_lock()
            .map_err(|e| format!("installation is in progress: {e}"))?;
        let directory = root.join("processes");
        safe_dir(&directory)?;
        let path = directory.join(format!("{}.lock", uuid::Uuid::new_v4().simple()));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|e| e.to_string())?;
        file.try_lock().map_err(|e| e.to_string())?;
        Ok(Self { _file: file })
    }
    /// # Errors
    /// Inaccessible/unrecognized process state prevents replacing an owned binary.
    pub fn has_active(root: &Path) -> Result<bool, String> {
        let directory = root.join("processes");
        if !directory.try_exists().map_err(|e| e.to_string())? {
            return Ok(false);
        }
        safe_dir(&directory)?;
        for entry in fs::read_dir(directory).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.extension().is_none_or(|e| e != "lock") {
                continue;
            }
            read_file(&path)?;
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .map_err(|e| e.to_string())?;
            match file.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => return Ok(true),
                Err(TryLockError::Error(e)) => return Err(e.to_string()),
            }
        }
        Ok(false)
    }
}
