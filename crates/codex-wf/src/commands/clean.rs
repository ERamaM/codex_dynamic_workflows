use crate::{commands, runner};
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use wf_core::{AgentOutcome, RunEvent};
use wf_store::{JournalEntry, RunDir, RunLock};

#[derive(Debug, Clone)]
pub struct CleanOptions {
    pub older_than: Duration,
    pub apply: bool,
    pub now: SystemTime,
}
#[derive(Debug, Default, Serialize)]
pub struct CleanReport {
    pub candidates: Vec<PathBuf>,
    pub removed: Vec<PathBuf>,
    pub skipped: Vec<CleanSkip>,
}
#[derive(Debug, Serialize)]
pub struct CleanSkip {
    pub path: PathBuf,
    pub reason: String,
}

fn linked(path: &Path) -> Result<bool, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let link = meta.file_type().is_symlink();
    #[cfg(windows)]
    let link = {
        use std::os::windows::fs::MetadataExt;
        link || meta.file_attributes() & 0x400 != 0
    };
    Ok(link)
}
fn guard_tree(root: &Path) -> Result<(), String> {
    let mut pending = vec![root.to_path_buf()];
    let mut count = 0;
    while let Some(path) = pending.pop() {
        count += 1;
        if count > 100_000 {
            return Err("inspection exceeds 100000 entries; preserve for manual inspection".into());
        }
        if linked(&path)? {
            return Err(format!("linked content preserved: {}", path.display()));
        }
        if path.file_name().is_some_and(|name| name == ".git") {
            return Err("Git content preserved".into());
        }
        if path.is_dir() {
            for child in fs::read_dir(&path).map_err(|e| e.to_string())? {
                pending.push(child.map_err(|e| e.to_string())?.path());
            }
        }
    }
    Ok(())
}
fn kept_outcome(outcome: &AgentOutcome) -> Result<bool, String> {
    if let AgentOutcome::Completed {
        worktree: Some(tree),
        ..
    } = outcome
    {
        return tree.path.try_exists().map_err(|e| e.to_string());
    }
    Ok(false)
}
fn eligible(dir: &RunDir, options: &CleanOptions) -> Result<(), String> {
    let state: runner::RunnerState = runner::read_json(&dir.state_path())?;
    if !matches!(
        state.status.as_str(),
        "completed" | "failed" | "stopped" | "interrupted" | "prepared"
    ) {
        return Err(format!("active or unknown state: {}", state.status));
    }
    let mut modified = state.updated_at.unwrap_or(
        fs::metadata(dir.state_path())
            .and_then(|m| m.modified())
            .map_err(|e| e.to_string())?,
    );
    for path in [dir.events_path(), dir.journal_path(), dir.result_path()] {
        match fs::metadata(&path).and_then(|meta| meta.modified()) {
            Ok(time) => modified = modified.max(time),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{}: {error}", path.display())),
        }
    }
    if options.now.duration_since(modified).unwrap_or_default() < options.older_than {
        return Err("newer than age threshold".into());
    }
    let trees = dir.path().join("worktrees");
    if trees.exists()
        && fs::read_dir(trees)
            .map_err(|e| e.to_string())?
            .next()
            .is_some()
    {
        return Err("retained worktrees preserved (including interrupted agents)".into());
    }
    for event in wf_store::read_events(dir).map_err(|e| e.to_string())? {
        if let RunEvent::AgentFinished { outcome, .. } | RunEvent::AgentReused { outcome, .. } =
            event
            && kept_outcome(&outcome)?
        {
            return Err("retained worktree preserved".into());
        }
    }
    if dir.journal_path().exists() {
        for entry in wf_store::read_journal(dir.journal_path()).map_err(|e| e.to_string())? {
            if let JournalEntry::AgentFinished { outcome, .. } = entry
                && kept_outcome(&outcome)?
            {
                return Err("journal retained worktree preserved".into());
            }
        }
    }
    Ok(())
}
/// Inspect manual cleanup candidates; deletion requires `apply=true`.
/// # Errors
/// Reports invalid roots, inaccessible runs or failed deletion (with retained path).
pub fn clean_runs(root: &Path, options: &CleanOptions) -> Result<CleanReport, String> {
    let mut report = CleanReport::default();
    if !root.try_exists().map_err(|e| e.to_string())? {
        return Ok(report);
    }
    for ancestor in root.ancestors() {
        if linked(ancestor)? {
            return Err("cleanup root cannot contain links".into());
        }
    }
    let runs = root.join("runs");
    if !runs.try_exists().map_err(|e| e.to_string())? {
        return Ok(report);
    }
    if linked(&runs)? {
        return Err("runs directory cannot be linked".into());
    }
    let runs = runs.canonicalize().map_err(|e| e.to_string())?;
    for dir in commands::list_runs(root)? {
        let check = guard_tree(dir.path()).and_then(|()| eligible(&dir, options));
        let lease = match check.and_then(|()| RunLock::acquire(&dir).map_err(|e| e.to_string())) {
            Ok(lease) => lease,
            Err(reason) => {
                report.skipped.push(CleanSkip {
                    path: dir.path().into(),
                    reason,
                });
                continue;
            }
        };
        report.candidates.push(dir.path().into());
        if !options.apply {
            continue;
        }
        // Recheck under the kernel lease, then remove only a direct child of the
        // resolved runs directory. Rename prevents a new runner claiming this path.
        guard_tree(dir.path())?;
        eligible(&dir, options)?;
        let target = dir.path().canonicalize().map_err(|e| e.to_string())?;
        if target.parent() != Some(runs.as_path()) {
            return Err("cleanup target escaped runs directory".into());
        }
        let tombstone = runs.join(format!("cleaning-{}", uuid::Uuid::new_v4().simple()));
        if tombstone.parent() != Some(runs.as_path()) {
            return Err("cleanup destination escaped runs directory".into());
        }
        let marker = target.join(".cleaning");
        // Windows refuses renaming a directory containing a locked file. Claim
        // persistently while leased; all new RunLock acquisitions reject the claim.
        let claim = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker)
            .map_err(|e| e.to_string())?;
        claim.sync_all().map_err(|e| e.to_string())?;
        drop(claim);
        drop(lease);
        if let Err(error) = fs::rename(&target, &tombstone) {
            fs::remove_file(&marker)
                .map_err(|e| format!("cleanup claim retained at {}: {e}", marker.display()))?;
            return Err(format!(
                "cannot claim cleanup target {}: {error}",
                target.display()
            ));
        }
        guard_tree(&tombstone)?;
        fs::remove_dir_all(&tombstone).map_err(|e| {
            format!(
                "cleanup incomplete; retained at {}: {e}",
                tombstone.display()
            )
        })?;
        report.removed.push(target);
    }
    Ok(report)
}
