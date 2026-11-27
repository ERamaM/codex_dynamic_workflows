//! Check or apply the patch from a recorded, preserved local worktree.
use std::{ffi::OsStr, io::Write, path::Path};
use wf_core::AgentOutcome;
use wf_store::{JournalEntry, RunLock};

const MAX_PATCH_BYTES: usize = 64 * 1024 * 1024;

pub(crate) fn apply(
    root: &Path,
    run_id: &str,
    agent_id: &str,
    check: bool,
    force: bool,
) -> Result<String, String> {
    let dir = super::select_run(root, Some(run_id))?;
    let _lease = RunLock::acquire(&dir).map_err(|e| e.to_string())?;
    let entries = wf_store::read_journal(dir.journal_path()).map_err(|e| e.to_string())?;
    let tree = entries
        .into_iter()
        .rev()
        .find_map(|entry| match entry {
            JournalEntry::AgentFinished {
                agent_id: id,
                outcome: AgentOutcome::Completed { worktree, .. },
                ..
            } if id == agent_id => worktree,
            _ => None,
        })
        .filter(|tree| tree.changed)
        .ok_or("agent has no preserved changed worktree")?;
    let config = crate::runner::RunConfig::load(&dir)?;
    let destination = crate::repo::git::apply_destination(&config.cwd, force)?;
    let patch = crate::repo::git::preserved_patch(
        &config.cwd,
        &dir.path().join("worktrees"),
        &tree,
        MAX_PATCH_BYTES,
        false,
    )?;
    if patch.truncated {
        return Err("worktree patch exceeds 64 MiB".into());
    }
    if patch.bytes.is_empty() {
        return Ok("No worktree changes to apply.".into());
    }
    let mut file = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
    file.write_all(&patch.bytes).map_err(|e| e.to_string())?;
    file.flush().map_err(|e| e.to_string())?;
    wf_codex::git_output(
        &destination,
        &[
            OsStr::new("apply"),
            OsStr::new("--check"),
            OsStr::new("--"),
            file.path().as_os_str(),
        ],
    )?;
    if check {
        return Ok(format!("Patch applies cleanly. {}", patch.stat));
    }
    wf_codex::git_output(
        &destination,
        &[
            OsStr::new("apply"),
            OsStr::new("--"),
            file.path().as_os_str(),
        ],
    )?;
    Ok(format!("Applied worktree patch. {}", patch.stat))
}
