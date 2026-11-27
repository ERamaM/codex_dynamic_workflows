use std::{
    fs::{File, TryLockError},
    path::PathBuf,
};

/// Kernel-backed lifetime of the caller's private hosted-session frontend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionLease(PathBuf);

impl SessionLease {
    #[must_use]
    pub const fn new(path: PathBuf) -> Self {
        Self(path)
    }

    /// # Errors
    /// Rejects non-absolute, linked, inaccessible or invalid lease files.
    pub fn is_held(&self) -> Result<bool, String> {
        if !self.0.is_absolute() {
            return Err("host lease path must be absolute".into());
        }
        let metadata = match self.0.symlink_metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.to_string()),
        };
        if !metadata.is_file() {
            return Err("host lease must be a regular file".into());
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x400 != 0 {
                return Err("host lease must not be a reparse point".into());
            }
        }
        let file = match File::open(&self.0) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.to_string()),
        };
        match file.try_lock_shared() {
            Ok(()) => Ok(false),
            Err(TryLockError::WouldBlock) => Ok(true),
            Err(TryLockError::Error(error)) => Err(error.to_string()),
        }
    }
}
