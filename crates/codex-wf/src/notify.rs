//! Completion visibility without guessing the identity of a calling Codex session.
use serde::Serialize;
use wf_core::{RunEvent, RunStatus};
use wf_store::RunDir;

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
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
        if crate::runner::RunConfig::load(dir)?
            .notification_session
            .is_some()
        {
            return launch_delivery(dir, notice);
        }
        wf_store::append_event(dir,&RunEvent::Log {message:format!("Workflow {} finished ({}). Read workflow_result; automatic session delivery is unavailable.",notice.run_id,notice.status)}).map_err(|e|e.to_string())
    }
}
fn launch_delivery(dir: &RunDir, notice: &Notice) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let root = dir
        .path()
        .parent()
        .and_then(std::path::Path::parent)
        .ok_or("run root unavailable")?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.path().join("notification.log"))
        .map_err(|e| e.to_string())?;
    let mut command = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    command
        .args(["notify", &notice.run_id])
        .env("CODEX_WF_HOME", root)
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    let mut command = process_wrap::std::CommandWrap::from(command);
    #[cfg(windows)]
    command.wrap(process_wrap::std::CreationFlags(
        windows::Win32::System::Threading::DETACHED_PROCESS
            | windows::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP,
    ));
    #[cfg(unix)]
    command.wrap(process_wrap::std::ProcessSession);
    command.spawn().map_err(|e| e.to_string())?;
    Ok(())
}
/// # Errors
/// Delivers id/status only, retries busy (never ambiguous errors), stops on host closure.
pub async fn deliver(
    root: &std::path::Path,
    id: &str,
    delivery: &dyn wf_watch::Delivery,
) -> Result<(), String> {
    let dir = crate::commands::select_run(root, Some(id))?;
    let session = crate::runner::RunConfig::load(&dir)?
        .notification_session
        .ok_or("workflow has no hosted caller")?;
    let notice_path = dir.path().join("notification.json");
    let notice: Notice = crate::runner::read_json(&notice_path)?;
    let modified = || {
        std::fs::metadata(&notice_path)
            .and_then(|meta| meta.modified())
            .map_err(|error| error.to_string())
    };
    let published_at = modified()?;
    let text = serde_json::to_string(&notice).map_err(|e| e.to_string())?;
    let message = wf_watch::wrap_external_event(
        "workflow finished",
        "Completion notice; use workflow_result for details",
        &[text],
    );
    let sending = async {
        let mut delay = std::time::Duration::from_secs(1);
        loop {
            if modified()? != published_at || crate::runner::status(&dir)?.status != notice.status {
                return Ok("superseded");
            }
            match delivery.send(&session, &message).await {
                Ok(()) => return Ok("queued"),
                Err(wf_watch::DeliveryError::Busy | wf_watch::DeliveryError::Transient(_)) => {
                    tokio::time::sleep(delay).await;
                    delay = (delay * 2).min(std::time::Duration::from_secs(30));
                }
                Err(e) => return Err(e.to_string()),
            }
        }
    };
    let closed = async {
        loop {
            if !delivery.is_alive(&session).map_err(|e| e.to_string())? {
                return Ok::<_, String>("session_closed");
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    };
    let elapsed = published_at.elapsed().unwrap_or_default();
    let ttl = std::time::Duration::from_mins(15).saturating_sub(elapsed);
    let result = tokio::select! { biased; ()=tokio::time::sleep(ttl)=>Ok("expired"), r=closed=>r, r=sending=>r };
    if modified()? != published_at {
        return Ok(());
    }
    crate::runner::write_json(
        &dir.path().join("notification-delivery.json"),
        &serde_json::json!({"state":result.as_ref().ok(),"error":result.as_ref().err()}),
    )?;
    result.map(|_| ())
}
/// # Errors
/// Native entry point; never launches/resumes a closed Codex session.
pub async fn run_current(root: &std::path::Path, id: &str) -> Result<(), String> {
    let dir = crate::commands::select_run(root, Some(id))?;
    let backend = std::sync::Arc::new(wf_codex::CodexBackend {
        program: wf_codex::resolve_codex(&wf_codex::Env::current())?,
        cwd: crate::runner::RunConfig::load(&dir)?.cwd,
        run_dir: dir.path().into(),
    });
    deliver(
        root,
        id,
        &wf_watch::CodexQueueDelivery::new(root.into(), backend),
    )
    .await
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
