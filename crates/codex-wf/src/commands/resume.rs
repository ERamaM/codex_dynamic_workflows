use crate::runner::{RunConfig, status};
use wf_core::SandboxMode;
use wf_store::{RunDir, read_journal};

/// # Errors
/// Rejects live, completed-without-force or journal-less runs.
pub fn validate_resume(dir: &RunDir, force: bool) -> Result<(), String> {
    wf_store::RunLock::refuse_cleanup(dir).map_err(|error| error.to_string())?;
    let state = status(dir)?;
    if matches!(state.status.as_str(), "running" | "paused") {
        return Err("run is already running; use continue to remove a pause".into());
    }
    if state.status == "completed" && !force {
        return Err("completed run requires --force".into());
    }
    if !dir.journal_path().is_file() {
        return Err("nothing to resume".into());
    }
    let entries = read_journal(dir.journal_path()).map_err(|e| e.to_string())?;
    wf_engine::ReusePolicy::from_journal_and_events(
        &entries,
        &wf_store::read_events(dir).map_err(|e| e.to_string())?,
    )?;
    Ok(())
}
/// # Errors
/// Reports invalid saved input; Git inspection failures become explicit warnings.
pub fn resume_warning(dir: &RunDir) -> Result<Option<String>, String> {
    let cfg = RunConfig::load(dir)?;
    let meta: wf_engine::WorkflowMeta = crate::runner::read_json(&dir.path().join("meta.json"))?;
    let entries = read_journal(dir.journal_path()).map_err(|e| e.to_string())?;
    let writing = meta.sandbox == SandboxMode::WorkspaceWrite
        || entries.iter().any(|e| {
            matches!(
                e,
                wf_store::JournalEntry::AgentStarted {
                    sandbox: SandboxMode::WorkspaceWrite,
                    ..
                }
            )
        });
    if !writing {
        return Ok(None);
    }
    match wf_codex::git_output(&cfg.cwd,&["status".as_ref(),"--porcelain=v1".as_ref(),"--untracked-files=all".as_ref()]) {
        Ok(bytes) if bytes.is_empty()=>Ok(None),
        Ok(_)=>Ok(Some("workspace-write agents may have left partial edits; working tree has uncommitted changes".into())),
        Err(error)=>Ok(Some(format!("cannot verify partial workspace-write edits: {error}"))),
    }
}
