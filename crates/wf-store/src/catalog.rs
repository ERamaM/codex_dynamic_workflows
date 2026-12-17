//! Reversible catalog of versioned workflow packages with pinned verification.

mod install;
mod model;
mod running;
mod storage;

use crate::package::{Manifest, Package};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Inspects the verified changes and policy impact of installing a package.
///
/// # Errors
/// Rejects invalid packages, corrupted catalog state or unresolvable dependencies.
pub fn inspect(root: &Path, pkg: &Package) -> Result<Value, String> {
    install::inspect(root, pkg)
}

/// Installs a package after verifying the caller's pinned canonical digest.
///
/// # Errors
/// Rejects digest mismatches, policy increases, invalid dependency graphs,
/// links, corrupted catalog state or staging failures.
pub fn install(root: &Path, pkg: &Package, expected_sha256: &str) -> Result<Value, String> {
    install::install(root, pkg, expected_sha256)
}

/// Atomically re-activates the previously installed version of a workflow.
///
/// # Errors
/// Rejects unknown ids, missing history, dependency cycles, policy increases
/// or corrupted retained versions.
pub fn rollback(root: &Path, id: &str) -> Result<Value, String> {
    install::rollback(root, id)
}

/// Removes the active pointer while retaining version content and checking references.
///
/// # Errors
/// Rejects unknown ids, packages required by dependents, running references
/// or corrupted catalog state.
pub fn uninstall(root: &Path, id: &str) -> Result<Value, String> {
    install::uninstall(root, id)
}

/// Returns active manifests with absolute verified entry paths.
///
/// # Errors
/// Rejects links, corrupt pointers, tampered content or manifests.
pub fn active(root: &Path) -> Result<Vec<(Manifest, PathBuf)>, String> {
    storage::load_active(root).map(|items| {
        items
            .into_iter()
            .map(|item| (item.manifest, item.entry))
            .collect()
    })
}
