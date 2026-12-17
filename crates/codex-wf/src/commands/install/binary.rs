use super::{InstallPaths, Manifest, atomic, read_file, safe_dir};
use crate::commands::{self, digest};
use std::{fs, path::Path};
use wf_store::RunLock;
pub(super) fn ensure_inactive(root: &Path) -> Result<(), String> {
    if commands::activity::ActivityLease::has_active(root)? {
        return Err(
            "Previous codex-wf MCP server process is active; close or reload the calling Codex before changing its installation. Running processes are never terminated automatically."
                .into(),
        );
    }
    for dir in commands::list_runs(root)? {
        let _lease = RunLock::acquire(&dir)
            .map_err(|e| format!("active or unreadable run prevents installation changes: {e}"))?;
    }
    for paths in commands::watcher::list(root)? {
        if commands::watcher::status(root, paths.id())?.status == "running" {
            return Err("active monitor/loop prevents installation changes".into());
        }
    }
    let sessions = root.join("sessions");
    if sessions.try_exists().map_err(|e| e.to_string())? {
        safe_dir(root, &sessions)?;
        for entry in fs::read_dir(sessions).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let id = entry
                .file_name()
                .into_string()
                .map_err(|_| "invalid session directory")?;
            if wf_watch::SessionHost::is_alive(
                root,
                &wf_watch::SessionRef {
                    thread_id: "install-guard".into(),
                    host_id: id,
                },
            )? {
                return Err("hosted session active; close it before installation changes".into());
            }
        }
    }
    Ok(())
}
pub(super) fn verify_target(
    paths: &InstallPaths,
    source: &[u8],
    known: &[&Manifest],
) -> Result<bool, String> {
    let target = paths.installed_binary();
    if let Some(bytes) = read_file(&paths.state_root, &target)? {
        if bytes == source {
            return Ok(false);
        }
        let actual = digest(&bytes);
        if !known
            .iter()
            .any(|manifest| manifest.binary_hash.as_ref() == Some(&actual))
        {
            return Err(
                "installed binary has user changes or no ownership manifest; preserving it".into(),
            );
        }
    }
    Ok(true)
}

pub(super) fn copy(
    paths: &InstallPaths,
    source: &[u8],
    known: &[&Manifest],
) -> Result<bool, String> {
    if !verify_target(paths, source, known)? {
        return Ok(false);
    }
    let target = paths.installed_binary();
    safe_dir(&paths.state_root, &paths.state_root.join("bin"))?;
    replace(&paths.state_root, &target, source)
        .map_err(|e| format!("cannot replace binary; close active processes and retry: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    Ok(true)
}

#[cfg(not(windows))]
fn replace(root: &Path, target: &Path, source: &[u8]) -> Result<(), String> {
    atomic(root, target, source)
}

#[cfg(windows)]
fn replace(root: &Path, target: &Path, source: &[u8]) -> Result<(), String> {
    let Err(error) = atomic(root, target, source) else {
        return Ok(());
    };
    if !target.is_file() {
        return Err(error);
    }
    let previous = target.with_file_name(format!(
        "codex-wf-replaced-{}.exe",
        uuid::Uuid::new_v4().simple()
    ));
    fs::rename(target, &previous)
        .map_err(|rename| format!("{error}; cannot stage existing binary: {rename}"))?;
    if let Err(error) = atomic(root, target, source) {
        fs::rename(&previous, target).map_err(|restore| {
            format!("{error}; cannot restore {}: {restore}", previous.display())
        })?;
        return Err(error);
    }
    if let Err(error) = fs::remove_file(&previous) {
        eprintln!(
            "Could not remove replaced binary {}: {error}",
            previous.display()
        );
    }
    Ok(())
}
pub(super) fn remove(
    paths: &InstallPaths,
    manifest: &Manifest,
) -> Result<(bool, Option<String>), String> {
    if manifest.executable != paths.installed_binary() {
        return Ok((false, None));
    }
    let target = paths.installed_binary();
    let Some(bytes) = read_file(&paths.state_root, &target)? else {
        return Ok((false, None));
    };
    if manifest
        .binary_hash
        .as_ref()
        .is_none_or(|hash| *hash != digest(&bytes))
    {
        return Ok((
            false,
            Some("Installed binary was modified; preserved".into()),
        ));
    }
    #[cfg(windows)]
    if std::env::current_exe()
        .map_err(|e| e.to_string())?
        .canonicalize()
        .map_err(|e| e.to_string())?
        == target.canonicalize().map_err(|e| e.to_string())?
    {
        self_replace::self_delete_outside_path(target.parent().ok_or("binary has no parent")?)
            .map_err(|e| e.to_string())?;
        let _ = fs::remove_dir(paths.state_root.join("bin"));
        return Ok((true, None));
    }
    fs::remove_file(target).map_err(|e| e.to_string())?;
    let _ = fs::remove_dir(paths.state_root.join("bin"));
    Ok((true, None))
}
