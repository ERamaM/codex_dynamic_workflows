use crate::{commands, runner::RunConfig};
use wf_store::RunDir;

#[derive(Debug)]
struct StagedRun(Option<RunDir>);

impl Drop for StagedRun {
    fn drop(&mut self) {
        if let Some(dir) = &self.0
            && wf_store::refuse_links(dir.path()).is_ok()
            && !crate::runner::startup_pending(dir)
            && wf_store::RunLock::is_held(dir).is_ok_and(|held| !held)
        {
            let _ = std::fs::remove_dir_all(dir.path());
        }
    }
}

pub(super) fn launch_candidate(
    candidate: &RunDir,
    original: Option<&RunDir>,
    expected_resume: Option<&str>,
    launch: impl FnOnce(&RunDir) -> Result<u32, String>,
) -> Result<String, String> {
    let mut staging = StagedRun(Some(candidate.clone()));
    let config = RunConfig::load(candidate)?;
    let (_, references) = commands::preview_with_references(candidate, original)?;
    if config.prepared_references != references {
        return Err("static references changed since workflow validation".into());
    }
    if let Some(original) = original {
        let expected = expected_resume.ok_or("resume identity missing")?;
        launch_resume(candidate, original, expected, launch)?;
        commands::run_id(original)
    } else {
        launch(candidate)?;
        staging.0 = None;
        commands::run_id(candidate)
    }
}

fn launch_resume(
    candidate: &RunDir,
    original: &RunDir,
    expected: &str,
    launch: impl FnOnce(&RunDir) -> Result<u32, String>,
) -> Result<(), String> {
    let lease = wf_store::RunLock::acquire(original).map_err(|error| error.to_string())?;
    if resume_fingerprint(original)? != expected {
        return Err("resume source, state or journal changed since workflow validation".into());
    }
    let before = resume_files(original)?;
    let proposed = resume_files(candidate)?;
    let log = log_fingerprint(original)?;
    if let Err(error) = apply_resume_files(original, &proposed) {
        return Err(restore_error(original, &before, error));
    }
    drop(lease);
    if let Err(error) = launch(original) {
        let _lease = wf_store::RunLock::acquire(original).map_err(|lease| {
            format!("{error}; cannot restore resume while runner holds its lease: {lease}")
        })?;
        if log_fingerprint(original)? == log && resume_files(original)? == proposed {
            return Err(restore_error(original, &before, error));
        }
        return Err(error);
    }
    Ok(())
}

const RESUME_FILES: [&str; 5] = [
    "script.js",
    "meta.json",
    "run.json",
    "args.json",
    "state.json",
];

fn resume_files(dir: &RunDir) -> Result<Vec<Vec<u8>>, String> {
    RESUME_FILES
        .iter()
        .map(|name| std::fs::read(dir.path().join(name)).map_err(|error| error.to_string()))
        .collect()
}

fn apply_resume_files(dir: &RunDir, bytes: &[Vec<u8>]) -> Result<(), String> {
    for (name, content) in RESUME_FILES.into_iter().zip(bytes) {
        let path = dir.path().join(name);
        wf_store::refuse_links(&path).map_err(|error| error.to_string())?;
        crate::runner::write_bytes(&path, content)?;
    }
    Ok(())
}

fn restore_error(dir: &RunDir, before: &[Vec<u8>], error: String) -> String {
    match apply_resume_files(dir, before) {
        Ok(()) => error,
        Err(restore) => format!("{error}; could not restore the original resume files: {restore}"),
    }
}

pub(super) fn resume_fingerprint(dir: &RunDir) -> Result<String, String> {
    let state = std::fs::read(dir.state_path()).map_err(|e| e.to_string())?;
    Ok(commands::digest(
        format!(
            "{}:{}:{}",
            fingerprint(dir)?,
            log_fingerprint(dir)?,
            commands::digest(&state)
        )
        .as_bytes(),
    ))
}

fn log_fingerprint(dir: &RunDir) -> Result<String, String> {
    let journal = std::fs::read(dir.journal_path()).map_err(|error| error.to_string())?;
    let events = match std::fs::read(dir.events_path()) {
        Ok(events) => events,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error.to_string()),
    };
    Ok(format!(
        "{}:{}",
        commands::digest(&journal),
        commands::digest(&events)
    ))
}

fn fingerprint(dir: &RunDir) -> Result<String, String> {
    let mut bytes = Vec::new();
    for path in [
        dir.script_path(),
        dir.path().join("run.json"),
        dir.path().join("args.json"),
        dir.path().join("meta.json"),
    ] {
        let content = std::fs::read(path).map_err(|e| e.to_string())?;
        bytes.extend_from_slice(&content.len().to_le_bytes());
        bytes.extend_from_slice(&content);
    }
    Ok(commands::digest(&bytes))
}
