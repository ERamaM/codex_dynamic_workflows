//! Kernel leases for native MCP processes that must not be replaced in place.
use super::install::{read_file, safe_dir};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    path::{Path, PathBuf},
};
#[derive(Debug)]
pub struct ActivityLease {
    file: Option<File>,
    path: PathBuf,
}
impl ActivityLease {
    /// # Errors
    /// Refuses linked storage, concurrent installation or inaccessible kernel locks.
    pub fn claim(root: &Path) -> Result<Self, String> {
        safe_dir(root, root)?;
        let gate = root.join("install.lock");
        read_file(root, &gate)?;
        let gate = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(gate)
            .map_err(|e| e.to_string())?;
        gate.try_lock_shared()
            .map_err(|e| format!("installation is in progress: {e}"))?;
        let directory = root.join("processes");
        safe_dir(root, &directory)?;
        let path = directory.join(format!("{}.lock", uuid::Uuid::new_v4().simple()));
        let temp =
            tempfile::NamedTempFile::new_in(&directory).map_err(|error| error.to_string())?;
        temp.as_file()
            .try_lock()
            .map_err(|error| error.to_string())?;
        let file = temp
            .persist_noclobber(&path)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            file: Some(file),
            path,
        })
    }
    /// # Errors
    /// Inaccessible/unrecognized process state prevents replacing an owned binary.
    pub fn has_active(root: &Path) -> Result<bool, String> {
        let directory = root.join("processes");
        if !directory.try_exists().map_err(|e| e.to_string())? {
            return Ok(false);
        }
        safe_dir(root, &directory)?;
        let mut active = false;
        for entry in fs::read_dir(directory).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.extension().is_none_or(|e| e != "lock") {
                continue;
            }
            match fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {}
                Ok(_) => return Err(format!("invalid activity lock: {}", path.display())),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.to_string()),
            }
            let file = match OpenOptions::new().read(true).write(true).open(&path) {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.to_string()),
            };
            match file.try_lock() {
                Ok(()) => {
                    drop(file);
                    if let Err(error) = fs::remove_file(&path)
                        && error.kind() != std::io::ErrorKind::NotFound
                    {
                        return Err(error.to_string());
                    }
                }
                Err(TryLockError::WouldBlock) => active = true,
                Err(TryLockError::Error(e)) => return Err(e.to_string()),
            }
        }
        Ok(active)
    }
}

impl Drop for ActivityLease {
    fn drop(&mut self) {
        drop(self.file.take());
        let _ = fs::remove_file(&self.path);
    }
}
