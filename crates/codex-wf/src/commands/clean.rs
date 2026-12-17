use crate::{commands, runner};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use wf_core::{AgentOutcome, RunEvent};
use wf_store::{JournalEntry, RunDir, RunLock};
mod resources;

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
    Ok(wf_core::is_symlink_metadata(&meta))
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
fn fork_ancestors(runs: &[RunDir]) -> Result<BTreeSet<String>, String> {
    let mut ancestors = BTreeSet::new();
    for dir in runs {
        let path = dir.path().join("provenance.json");
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() && !wf_core::is_symlink_metadata(&metadata) => {}
            Ok(_) => return Err(format!("linked provenance preserved: {}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.to_string()),
        }
        wf_store::refuse_links(&path).map_err(|error| error.to_string())?;
        let bytes = fs::read(&path).map_err(|error| error.to_string())?;
        let value: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if let Some(parent) = value
            .get("forkedFrom")
            .or_else(|| value.get("ancestorRunId"))
            .and_then(serde_json::Value::as_str)
        {
            ancestors.insert(parent.to_owned());
        }
    }
    Ok(ancestors)
}

fn checkpoint_pins(dir: &RunDir, ancestors: &BTreeSet<String>) -> Result<(), String> {
    if let Some(run_id) = dir.path().file_name().and_then(|name| name.to_str())
        && ancestors.contains(run_id)
    {
        return Err("fork ancestor preserved by provenance".into());
    }
    if wf_store::checkpoint::pinned(dir)? {
        return Err("pinned checkpoint preserved".into());
    }
    if wf_store::checkpoint::recovery_pending(dir)? {
        return Err("pending checkpoint recovery preserved".into());
    }
    Ok(())
}

fn eligible(
    dir: &RunDir,
    options: &CleanOptions,
    ancestors: &BTreeSet<String>,
) -> Result<(), String> {
    checkpoint_pins(dir, ancestors)?;
    let state: runner::RunnerState = runner::read_json(&dir.state_path())?;
    if state.status == "prepared" && runner::startup_pending(dir) {
        return Err("runner startup is in progress".into());
    }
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
    let metadata = match fs::symlink_metadata(root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(report),
        Err(error) => return Err(error.to_string()),
    };
    if !metadata.is_dir() || wf_core::is_symlink_metadata(&metadata) {
        return Err("cleanup root must be an unlinked directory".into());
    }
    let canonical = wf_store::canonicalize_display(root).map_err(|error| error.to_string())?;
    let root = canonical.as_path();
    let runs = existing_dir(&root.join("runs"))?;
    let trash = if options.apply {
        let trash = root.join("trash");
        if runs.is_some() || trash.try_exists().map_err(|error| error.to_string())? {
            super::install::safe_dir(root, &trash)?;
            let trash = trash.canonicalize().map_err(|error| error.to_string())?;
            drain_tombstones(&trash, &mut report)?;
            if let Some(runs) = &runs {
                drain_tombstones(runs, &mut report)?;
                recover_claims(root, runs, &trash, options, &mut report)?;
            }
            Some(trash)
        } else {
            None
        }
    } else {
        None
    };
    let listed = commands::list_runs(root)?;
    let ancestors = fork_ancestors(&listed)?;
    for dir in listed {
        let check = guard_tree(dir.path()).and_then(|()| eligible(&dir, options, &ancestors));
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
        let (Some(runs), Some(trash)) = (&runs, &trash) else {
            continue;
        };
        // A fork can finish after the initial scan but before we acquire its source lease.
        let current = fork_ancestors(&commands::list_runs(root)?)?;
        match remove_run(&dir, runs, trash, options, &current, lease) {
            Ok(path) => report.removed.push(path),
            Err(reason) => report.skipped.push(CleanSkip {
                path: dir.path().into(),
                reason,
            }),
        }
    }
    if options.apply {
        resources::prune(root, options, &mut report)?;
    }
    Ok(report)
}

fn existing_dir(path: &Path) -> Result<Option<PathBuf>, String> {
    wf_store::refuse_links(path).map_err(|error| error.to_string())?;
    match path.canonicalize() {
        Ok(path) if path.is_dir() => Ok(Some(path)),
        Ok(_) => Err("expected cleanup directory".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn direct_child(path: &Path, parent: &Path) -> Result<PathBuf, String> {
    wf_store::refuse_links(path).map_err(|error| error.to_string())?;
    let canonical = path.canonicalize().map_err(|error| error.to_string())?;
    if canonical.parent() != Some(parent) {
        return Err("cleanup target escaped its directory".into());
    }
    Ok(canonical)
}

fn remove_tombstone(path: &Path, parent: &Path) -> Result<PathBuf, String> {
    let target = direct_child(path, parent)?;
    guard_tree(&target)?;
    if !target.join(".cleaning").is_file() {
        return Err("cleanup marker missing; preserving directory".into());
    }
    fs::remove_dir_all(&target).map_err(|error| {
        format!(
            "cleanup incomplete; retained at {}: {error}",
            target.display()
        )
    })?;
    Ok(target)
}

fn drain_tombstones(parent: &Path, report: &mut CleanReport) -> Result<(), String> {
    for entry in fs::read_dir(parent).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry
            .file_name()
            .to_str()
            .and_then(|name| name.strip_prefix("cleaning-"))
            .is_none_or(|id| uuid::Uuid::parse_str(id).is_err())
        {
            continue;
        }
        let path = entry.path();
        match remove_tombstone(&path, parent) {
            Ok(target) => report.removed.push(target),
            Err(reason) => report.skipped.push(CleanSkip { path, reason }),
        }
    }
    Ok(())
}

fn remove_run(
    dir: &RunDir,
    runs: &Path,
    trash: &Path,
    options: &CleanOptions,
    ancestors: &BTreeSet<String>,
    lease: RunLock,
) -> Result<PathBuf, String> {
    guard_tree(dir.path())?;
    eligible(dir, options, ancestors)?;
    let target = direct_child(dir.path(), runs)?;
    let tombstone = trash.join(format!("cleaning-{}", uuid::Uuid::new_v4().simple()));
    let marker = target.join(".cleaning");
    // Release the kernel lock after publishing the claim so Windows can rename the directory.
    let claim = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&marker)
        .map_err(|error| error.to_string())?;
    let synced = claim.sync_all();
    drop(claim);
    if let Err(error) = synced {
        let _ = fs::remove_file(&marker);
        return Err(error.to_string());
    }
    drop(lease);
    if let Err(error) = move_claim(&target, runs, &tombstone, trash) {
        if direct_child(&target, runs).is_ok() {
            fs::remove_file(&marker).map_err(|error| {
                format!("cleanup claim retained at {}: {error}", marker.display())
            })?;
        }
        return Err(format!(
            "cannot claim cleanup target {}: {error}",
            target.display()
        ));
    }
    remove_tombstone(&tombstone, trash)?;
    Ok(target)
}

fn move_claim(target: &Path, runs: &Path, tombstone: &Path, trash: &Path) -> Result<(), String> {
    let target = direct_child(target, runs)?;
    wf_store::refuse_links(trash).map_err(|error| error.to_string())?;
    fs::rename(&target, tombstone).map_err(|error| error.to_string())
}

fn recover_claims(
    root: &Path,
    runs: &Path,
    trash: &Path,
    options: &CleanOptions,
    report: &mut CleanReport,
) -> Result<(), String> {
    let listed = commands::list_runs(root)?;
    let ancestors = fork_ancestors(&listed)?;
    for dir in listed {
        let path = dir.path();
        let marker = path.join(".cleaning");
        match fs::symlink_metadata(&marker) {
            Ok(metadata) if metadata.is_file() && !wf_core::is_symlink_metadata(&metadata) => {}
            Ok(_) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.to_string()),
        }
        let recover = || {
            let target = direct_child(path, runs)?;
            if RunLock::is_held(&dir).map_err(|error| error.to_string())? {
                return Err("runner still holds the cleanup target".into());
            }
            guard_tree(&target)?;
            eligible(&dir, options, &ancestors)?;
            let tombstone = trash.join(format!("cleaning-{}", uuid::Uuid::new_v4().simple()));
            move_claim(&target, runs, &tombstone, trash)?;
            remove_tombstone(&tombstone, trash)?;
            Ok(target)
        };
        match recover() {
            Ok(target) => report.removed.push(target),
            Err(reason) => report.skipped.push(CleanSkip {
                path: path.into(),
                reason,
            }),
        }
    }
    Ok(())
}
