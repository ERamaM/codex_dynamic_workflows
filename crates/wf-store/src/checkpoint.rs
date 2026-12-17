//! Durable bounded checkpoints with preview, restore and recovery.
//!
//! Callers own mutations through `RunLock`; this module only persists metadata
//! and authorized text images below `worktrees/` and never reads Git state.

mod manifest;
mod paths;
mod preview;
mod restore;
#[cfg(test)]
mod tests;

use crate::RunDir;
use serde_json::Value;

/// Authorized pre/post images for one path relative to `dir.path()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
}

/// Capture a bounded checkpoint manifest and its authorized file blobs.
///
/// # Errors
/// Rejects unsafe paths, credentials, links, non-text images, invalid context
/// metadata or filesystem store corruption.
// Ownership keeps snapshot bytes private to the persistence operation.
#[allow(clippy::needless_pass_by_value)]
pub fn capture(
    dir: &RunDir,
    kind: &str,
    cursor: u64,
    context: Value,
    files: Vec<FileChange>,
) -> Result<String, String> {
    manifest::capture(dir, kind, cursor, context, &files)
}

/// List public-safe checkpoint and recovery metadata for a run.
///
/// # Errors
/// Reports malformed manifests, blobs or unsafe store paths.
pub fn list(dir: &RunDir) -> Result<Value, String> {
    manifest::list(dir)
}

/// Compute a preview hash bound to the owner and exact current file state.
///
/// # Errors
/// Rejects invalid owners, unknown checkpoints, manifest corruption or unsafe
/// store state.
pub fn preview(dir: &RunDir, id: &str, owner: &str) -> Result<Value, String> {
    preview::render_preview(dir, id, owner)
}

/// Apply a previewed checkpoint restore and roll back intact own writes on failure.
///
/// # Errors
/// Rejects stale hashes, conflicts, blocked paths, missing backups or unsafe
/// filesystem state; failed writes preserve verified backups for diagnosis.
pub fn restore(dir: &RunDir, id: &str, owner: &str, hash: &str) -> Result<Value, String> {
    restore::apply_previewed(dir, id, owner, hash)
}

/// Whether a private pin protects this run from garbage collection.
/// # Errors
/// Invalid directories prevent deletion.
pub fn pinned(dir: &RunDir) -> Result<bool, String> {
    let pins = dir.path().join("checkpoints/pins");
    if !paths::existing_private_dir(&pins)? {
        return Ok(false);
    }
    Ok(std::fs::read_dir(pins)
        .map_err(|e| e.to_string())?
        .next()
        .is_some())
}

/// Whether diagnostic files need to be retained.
/// # Errors
/// Corrupt recovery data blocks garbage collection.
pub fn recovery_pending(dir: &RunDir) -> Result<bool, String> {
    Ok(!restore::recovery_summary(dir)?.is_empty())
}
