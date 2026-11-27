use crate::{
    commands,
    runner::{RunConfig, WorkflowOwner},
};
use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};
use wf_store::RunDir;

#[derive(Debug)]
pub struct PendingStart {
    pub(super) candidate: RunDir,
    pub(super) resume: Option<RunDir>,
    pub(super) preview: String,
    fingerprint: String,
    resume_fingerprint: Option<String>,
    issued: Instant,
    _staging: StagedRun,
}

#[derive(Debug)]
pub(super) struct StagedRun(pub(super) Option<RunDir>);

impl Drop for StagedRun {
    fn drop(&mut self) {
        if let Some(dir) = &self.0
            && wf_store::refuse_links(dir.path()).is_ok()
        {
            let _ = std::fs::remove_dir_all(dir.path());
        }
    }
}
impl PendingStart {
    /// # Errors
    /// A hosted workflow can only be started by the exact caller that prepared it.
    pub fn verify_caller(&self, caller: Option<&wf_watch::SessionRef>) -> Result<(), String> {
        let config = RunConfig::load(&self.candidate)?;
        if config.notification_session.as_ref() != caller {
            return Err("workflow caller changed since prepare".into());
        }
        Ok(())
    }
    pub(super) fn verify_owner(&self, caller: &WorkflowOwner) -> Result<(), String> {
        if !RunConfig::load(&self.candidate)?.is_owned_by(caller) {
            return Err("workflow caller changed since prepare".into());
        }
        Ok(())
    }
    pub(super) fn issued_at(&self) -> Instant {
        self.issued
    }
    pub(super) fn new(
        candidate: RunDir,
        resume: Option<RunDir>,
        preview: String,
        mut staging: StagedRun,
    ) -> Result<Self, String> {
        let fingerprint = fingerprint(&candidate)?;
        let resume_fingerprint = resume.as_ref().map(resume_fingerprint).transpose()?;
        if resume.is_none() {
            staging.0 = None;
        }
        Ok(Self {
            fingerprint,
            resume_fingerprint,
            candidate,
            resume,
            preview,
            issued: Instant::now(),
            _staging: staging,
        })
    }
    fn verify(&self, now: Instant) -> Result<(), String> {
        if now.saturating_duration_since(self.issued) >= Duration::from_mins(15) {
            return Err("start token expired; prepare again".into());
        }
        if fingerprint(&self.candidate)? != self.fingerprint {
            return Err("prepared script or configuration changed; prepare again".into());
        }
        if self.resume.as_ref().map(resume_fingerprint).transpose()? != self.resume_fingerprint {
            return Err("resume source, state or journal changed; prepare again".into());
        }
        Ok(())
    }
    /// Launch the exact prepared workflow in response to the user's execution request.
    /// # Errors
    /// Rejects expiration, changed files, active resume or launch failures.
    pub fn launch(
        self,
        launch: impl FnOnce(&RunDir) -> Result<u32, String>,
    ) -> Result<String, String> {
        self.verify(Instant::now())?;
        let config = RunConfig::load(&self.candidate)?;
        let (_, current_references) =
            commands::preview_with_references(&self.candidate, self.resume.as_ref())?;
        if current_references != config.prepared_references {
            return Err(
                "static references changed since workflow preparation; prepare again".into(),
            );
        }
        if let Some(original) = &self.resume {
            self.launch_resume(original, launch)?;
            commands::run_id(original)
        } else {
            launch(&self.candidate)?;
            commands::run_id(&self.candidate)
        }
    }

    fn launch_resume(
        &self,
        original: &RunDir,
        launch: impl FnOnce(&RunDir) -> Result<u32, String>,
    ) -> Result<(), String> {
        let lease = wf_store::RunLock::acquire(original).map_err(|error| error.to_string())?;
        self.verify(Instant::now())?;
        let before = resume_files(original)?;
        let proposed = resume_files(&self.candidate)?;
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

fn resume_fingerprint(dir: &RunDir) -> Result<String, String> {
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

#[derive(Debug)]
pub struct WorkflowService {
    pub(super) root: PathBuf,
    pub(super) tokens: HashMap<String, PendingStart>,
}
impl WorkflowService {
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            tokens: HashMap::new(),
        }
    }
    /// Consume the token before launch, preventing simultaneous/replayed starts.
    /// # Errors
    /// Rejects missing, expired, modified or mismatched requests; every attempt consumes it.
    pub fn take(
        &mut self,
        token: &str,
        preview: &str,
        now: Instant,
    ) -> Result<PendingStart, String> {
        let pending = self
            .tokens
            .remove(token)
            .ok_or("invalid or consumed start token")?;
        if pending.preview != preview {
            return Err("start preview does not match prepared preview".into());
        }
        pending.verify(now)?;
        Ok(pending)
    }
}
