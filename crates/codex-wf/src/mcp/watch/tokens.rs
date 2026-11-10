use crate::{
    commands::{
        digest,
        watcher::{self, WatchDefinition, WatchPaths, WatcherState},
    },
    runner::read_json,
};
use serde::Serialize;
use std::time::{Duration, Instant};
use wf_watch::{SessionHost, SessionRef};
#[derive(Debug, Serialize)]
pub struct PreparedWatch {
    pub id: String,
    pub token: String,
    pub preview: String,
}
#[derive(Debug)]
pub struct PendingWatch {
    paths: WatchPaths,
    preview: String,
    hash: String,
    caller: SessionRef,
    issued: Instant,
}
impl PendingWatch {
    pub(super) fn new(paths: WatchPaths, preview: String) -> Result<Self, String> {
        let caller = paths.definition()?.session().clone();
        let hash = hash(&paths)?;
        Ok(Self {
            paths,
            preview,
            hash,
            caller,
            issued: Instant::now(),
        })
    }
    pub(super) fn fresh(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.issued) < Duration::from_mins(15)
    }
    pub(super) fn verify(
        &self,
        preview: &str,
        caller: &SessionRef,
        now: Instant,
    ) -> Result<(), String> {
        if !self.fresh(now) || self.preview != preview || self.caller != *caller {
            return Err("watch approval expired or caller/preview mismatch".into());
        }
        if hash(&self.paths)? != self.hash
            || self.paths.saved_state()?.status != "prepared"
            || self.paths.stop_marker().exists()
        {
            return Err("prepared watch changed or stopped; prepare again".into());
        }
        if !SessionHost::is_alive(self.paths.root(), caller)? {
            return Err("calling session closed".into());
        }
        if let WatchDefinition::Monitor(spec) = self.paths.definition()? {
            spec.validate()?;
        }
        Ok(())
    }
    /// # Errors
    /// Explicit refusal, changed files, closed callers and spawn errors start no work.
    pub fn launch(
        self,
        approved: bool,
        launch: impl FnOnce(&WatchPaths) -> Result<u32, String>,
    ) -> Result<String, String> {
        if !approved {
            return Err("watch was not approved; no command or wake started".into());
        }
        self.verify(&self.preview, &self.caller, Instant::now())?;
        crate::runner::write_json(&self.paths.path().join("approval.json"), &self.hash)?;
        WatcherState {
            status: "approved".into(),
            pid: None,
            end: None,
        }
        .save(&self.paths)?;
        if let Err(error) = launch(&self.paths) {
            watcher::request_stop(self.paths.root(), self.paths.id())?;
            return Err(error);
        }
        Ok(self.paths.id().into())
    }
}
pub(crate) fn hash(paths: &WatchPaths) -> Result<String, String> {
    let mut bytes = std::fs::read(paths.spec()).map_err(|e| e.to_string())?;
    let job = paths.path().join("job.json");
    if job.exists() {
        let value: serde_json::Value = read_json(&job)?;
        bytes.extend(serde_json::to_vec(&value).map_err(|e| e.to_string())?);
    }
    Ok(digest(&bytes))
}
