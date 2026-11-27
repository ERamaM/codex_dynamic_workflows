use super::{CleanOptions, CleanReport, CleanSkip, direct_child, existing_dir, guard_tree};
use crate::commands::{activity::ActivityLease, watcher};
use std::{fs, path::Path};

pub(super) fn prune(
    root: &Path,
    options: &CleanOptions,
    report: &mut CleanReport,
) -> Result<(), String> {
    ActivityLease::has_active(root)?;
    if let Some(parent) = existing_dir(&root.join("watchers"))? {
        for watcher in watcher::list(root)? {
            let state = watcher::status(root, watcher.id());
            match state {
                Ok(state)
                    if !matches!(state.status.as_str(), "prepared" | "approved" | "running") =>
                {
                    remove_old(watcher.path(), &parent, options, report);
                }
                Ok(_) => {}
                Err(reason) => report.skipped.push(CleanSkip {
                    path: watcher.path().into(),
                    reason,
                }),
            }
        }
    }
    if let Some(parent) = existing_dir(&root.join("sessions"))? {
        for entry in fs::read_dir(&parent).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let path = entry.path();
            let Some(id) = entry
                .file_name()
                .to_str()
                .filter(|id| id.starts_with("session-"))
                .map(str::to_owned)
            else {
                continue;
            };
            // The publisher writes both endpoint and kernel lease before exposing a host.
            if !path.join("host.lock").is_file() {
                continue;
            }
            let session = wf_watch::SessionRef {
                thread_id: "clean".into(),
                host_id: id,
            };
            match wf_watch::SessionHost::is_alive(root, &session) {
                Ok(false) => remove_old(&path, &parent, options, report),
                Ok(true) => {}
                Err(reason) => report.skipped.push(CleanSkip { path, reason }),
            }
        }
    }
    #[cfg(unix)]
    prune_sockets(root, options, report)?;
    Ok(())
}

fn old_enough(path: &Path, options: &CleanOptions) -> Result<bool, String> {
    let modified = fs::symlink_metadata(path)
        .and_then(|metadata| metadata.modified())
        .map_err(|error| error.to_string())?;
    Ok(options
        .now
        .duration_since(modified)
        .is_ok_and(|age| age >= options.older_than))
}

fn remove_old(path: &Path, parent: &Path, options: &CleanOptions, report: &mut CleanReport) {
    let result = (|| {
        let target = direct_child(path, parent)?;
        if !old_enough(&target, options)? {
            return Ok(None);
        }
        guard_tree(&target)?;
        fs::remove_dir_all(&target).map_err(|error| error.to_string())?;
        Ok(Some(target))
    })();
    match result {
        Ok(Some(target)) => report.removed.push(target),
        Ok(None) => {}
        Err(reason) => report.skipped.push(CleanSkip {
            path: path.into(),
            reason,
        }),
    }
}

#[cfg(unix)]
fn prune_sockets(
    root: &Path,
    options: &CleanOptions,
    report: &mut CleanReport,
) -> Result<(), String> {
    use std::os::unix::{fs::FileTypeExt, net::UnixStream};
    let Some(parent) = existing_dir(&root.join("ipc"))? else {
        return Ok(());
    };
    for entry in fs::read_dir(&parent).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        if path.extension().is_none_or(|extension| extension != "sock")
            || path
                .file_stem()
                .and_then(|name| name.to_str())
                .is_none_or(|name| uuid::Uuid::parse_str(name).is_err())
            || !entry
                .file_type()
                .map_err(|error| error.to_string())?
                .is_socket()
            || !old_enough(&path, options)?
        {
            continue;
        }
        let result = direct_child(&path, &parent).and_then(|path| {
            if UnixStream::connect(&path)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::ConnectionRefused)
            {
                fs::remove_file(&path).map_err(|error| error.to_string())?;
                return Ok(Some(path));
            }
            Ok(None)
        });
        match result {
            Ok(Some(target)) => report.removed.push(target),
            Ok(None) => {}
            Err(reason) => report.skipped.push(CleanSkip { path, reason }),
        }
    }
    Ok(())
}
