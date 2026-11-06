//! Completion visibility without guessing the identity of a calling Codex session.
use serde::Serialize;
use wf_core::{RunEvent, RunStatus};
use wf_store::RunDir;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub run_id: String,
    pub status: String,
}
impl Notice {
    /// # Errors
    /// Rejects invalid run ids; agent output, prompts and failure detail are excluded.
    pub fn new(id: &str, status: &RunStatus) -> Result<Self, String> {
        RunDir::open(std::path::Path::new("."), id).map_err(|e| e.to_string())?;
        let status = match status {
            RunStatus::Completed => "completed",
            RunStatus::Failed { .. } => "failed",
            RunStatus::Stopped => "stopped",
            RunStatus::Interrupted => "interrupted",
        };
        Ok(Self {
            run_id: id.into(),
            status: status.into(),
        })
    }
}
pub trait FinishNotifier: Send + Sync {
    /// # Errors
    /// Delivery errors are diagnostic and must never change the workflow result.
    fn notify(&self, dir: &RunDir, notice: &Notice) -> Result<(), String>;
}
#[derive(Debug)]
pub struct QueryNotifier;
impl FinishNotifier for QueryNotifier {
    fn notify(&self, dir: &RunDir, notice: &Notice) -> Result<(), String> {
        crate::runner::write_json(&dir.path().join("notification.json"), notice)?;
        wf_store::append_event(dir,&RunEvent::Log {message:format!("Workflow {} finished ({}). Read workflow_result; automatic session delivery is unavailable.",notice.run_id,notice.status)}).map_err(|e|e.to_string())
    }
}
pub(crate) fn finish(dir: &RunDir, status: &RunStatus, notifier: &dyn FinishNotifier) {
    let result = crate::commands::run_id(dir)
        .and_then(|id| Notice::new(&id, status))
        .and_then(|notice| notifier.notify(dir, &notice));
    if let Err(error) = result {
        let message =
            format!("Completion notification failed: {error}; workflow result is unchanged");
        eprintln!("{message}");
        let _ = crate::runner::write_json(&dir.path().join("notification-error.json"), &message);
        let _ = wf_store::append_event(dir, &RunEvent::Log { message });
    }
}
