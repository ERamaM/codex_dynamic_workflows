use crate::{commands, runner::RunConfig};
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
    pub(super) fn issued_at(&self) -> Instant {
        self.issued
    }
    pub(super) fn new(
        candidate: RunDir,
        resume: Option<RunDir>,
        preview: String,
    ) -> Result<Self, String> {
        Ok(Self {
            fingerprint: fingerprint(&candidate)?,
            resume_fingerprint: resume.as_ref().map(resume_fingerprint).transpose()?,
            candidate,
            resume,
            preview,
            issued: Instant::now(),
        })
    }
    fn verify(&self, now: Instant) -> Result<(), String> {
        if now.saturating_duration_since(self.issued) >= Duration::from_mins(15) {
            return Err("approval token expired; prepare again".into());
        }
        if fingerprint(&self.candidate)? != self.fingerprint {
            return Err("prepared script or configuration changed; prepare again".into());
        }
        if self.resume.as_ref().map(resume_fingerprint).transpose()? != self.resume_fingerprint {
            return Err("resume source, state or journal changed; prepare again".into());
        }
        Ok(())
    }
    /// Launch only after the trusted approval provider accepted this exact preview.
    /// # Errors
    /// Rejects refusal, expiration, changed files, active resume or launch failures.
    pub fn launch(
        self,
        approved: bool,
        launch: impl FnOnce(&RunDir) -> Result<u32, String>,
    ) -> Result<String, String> {
        if !approved {
            return Err("workflow was not approved; no runner started".into());
        }
        self.verify(Instant::now())?;
        let target = if let Some(original) = &self.resume {
            let _lease = wf_store::RunLock::acquire(original).map_err(|e| e.to_string())?;
            self.verify(Instant::now())?;
            let config = RunConfig::load(&self.candidate)?;
            let source = std::fs::read(self.candidate.script_path()).map_err(|e| e.to_string())?;
            let meta: serde_json::Value =
                crate::runner::read_json(&self.candidate.path().join("meta.json"))?;
            std::fs::write(original.script_path(), source).map_err(|e| e.to_string())?;
            crate::runner::write_json(&original.path().join("meta.json"), &meta)?;
            crate::runner::write_json(&original.path().join("run.json"), &config)?;
            crate::runner::write_json(&original.path().join("args.json"), &config.args)?;
            crate::runner::RunnerState {
                status: "prepared".into(),
                pid: None,
                paused: false,
                endpoint: None,
            }
            .save(original)?;
            original.clone()
        } else {
            self.candidate
        };
        launch(&target)?;
        commands::run_id(&target)
    }
}

fn resume_fingerprint(dir: &RunDir) -> Result<String, String> {
    let journal = std::fs::read(dir.journal_path()).map_err(|e| e.to_string())?;
    let state = std::fs::read(dir.state_path()).map_err(|e| e.to_string())?;
    Ok(commands::digest(
        format!(
            "{}:{}:{}",
            fingerprint(dir)?,
            commands::digest(&journal),
            commands::digest(&state)
        )
        .as_bytes(),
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
    /// Consume the token before approval, preventing simultaneous/replayed starts.
    /// # Errors
    /// Rejects missing, expired, modified or mismatched requests. Even refusal consumes it.
    pub fn take(
        &mut self,
        token: &str,
        preview: &str,
        now: Instant,
    ) -> Result<PendingStart, String> {
        let pending = self
            .tokens
            .remove(token)
            .ok_or("invalid or consumed approval token")?;
        if pending.preview != preview {
            return Err("approval preview does not match prepared preview".into());
        }
        pending.verify(now)?;
        Ok(pending)
    }
}
