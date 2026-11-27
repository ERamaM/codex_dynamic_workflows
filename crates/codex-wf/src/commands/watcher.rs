mod loops;
mod paths;
mod process;
use crate::runner::write_json;
pub use paths::WatchPaths;
pub use process::{launch, launch_with_program};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::Write,
    path::Path,
    sync::Arc,
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use wf_core::{HostAdminBackend, RunEvent, RunStatus};
use wf_watch::{
    CodexQueueDelivery, Delivery, MonitorEnd, MonitorEnvironment, MonitorSpec, SessionHost,
    SessionRef, run_monitor, run_monitor_with_backend,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "spec",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum WatchDefinition {
    Monitor(MonitorSpec),
    Loop(wf_watch::Job),
}
impl WatchDefinition {
    #[must_use]
    pub fn session(&self) -> &SessionRef {
        match self {
            Self::Monitor(spec) => &spec.session,
            Self::Loop(job) => &job.session,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatcherState {
    pub status: String,
    pub pid: Option<u32>,
    pub end: Option<MonitorEnd>,
}
impl WatcherState {
    /// # Errors
    /// Reports atomic state persistence failures.
    pub fn save(&self, paths: &WatchPaths) -> Result<(), String> {
        write_json(&paths.state(), self)
    }
}
fn lease(paths: &WatchPaths) -> Result<File, String> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(paths.path().join("watcher.lock"))
        .map_err(|e| e.to_string())?;
    file.try_lock()
        .map_err(|e| format!("watcher already running or lease unavailable: {e}"))?;
    Ok(file)
}
/// # Errors
/// Validates metadata and host before creating a prepared, non-running monitor.
pub fn prepare_monitor(root: &Path, mut spec: MonitorSpec) -> Result<WatchPaths, String> {
    let paths = WatchPaths::open(root, &spec.id)?;
    if !SessionHost::is_alive(root, &spec.session)? {
        return Err("calling hosted session is closed; use codex-wf session".into());
    }
    spec.codex_home = SessionHost::endpoint(root, &spec.session)?.home;
    spec.stderr_path = paths.stderr();
    spec.validate()?;
    spec.cwd = spec
        .cwd
        .canonicalize()
        .map_err(|error| format!("cannot canonicalize monitor working directory: {error}"))?;
    paths.create()?;
    paths.save_definition(&WatchDefinition::Monitor(spec))?;
    WatcherState {
        status: "prepared".into(),
        pid: None,
        end: None,
    }
    .save(&paths)?;
    Ok(paths)
}
/// Inspect the kernel lease rather than trusting a reusable pid.
/// # Errors
/// Reports corrupt/missing state or inaccessible ownership.
pub fn status(root: &Path, id: &str) -> Result<WatcherState, String> {
    let paths = WatchPaths::open(root, id)?;
    let mut state = paths.saved_state()?;
    if state.status == "running" {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(paths.path().join("watcher.lock"))
            .map_err(|e| e.to_string())?;
        match file.try_lock() {
            Ok(()) => {
                state = paths.saved_state()?;
                if state.status != "running" {
                    return Ok(state);
                }
                let definition = paths.definition()?;
                let closed = !SessionHost::is_alive(root, definition.session())?;
                state.status = if closed {
                    "session_closed"
                } else {
                    "interrupted"
                }
                .into();
                state.pid = None;
                state.end = closed.then_some(MonitorEnd::SessionClosed);
                state.save(&paths)?;
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(e)) => return Err(e.to_string()),
        }
    }
    Ok(state)
}
/// # Errors
/// Creates an idempotent stop request for this exact watcher id.
pub fn request_stop(root: &Path, id: &str) -> Result<(), String> {
    let paths = WatchPaths::open(root, id)?;
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(paths.stop_marker())
    {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.to_string()),
    }
    let state = status(root, id)?;
    if matches!(state.status.as_str(), "prepared" | "approved") {
        WatcherState {
            status: "stopped".into(),
            pid: None,
            end: Some(MonitorEnd::Cancelled),
        }
        .save(&paths)?;
    }
    Ok(())
}
/// # Errors
/// Lists only well-formed, unlinked watcher directories; never traverses another root.
pub fn list(root: &Path) -> Result<Vec<WatchPaths>, String> {
    let parent = root.join("watchers");
    if !parent.try_exists().map_err(|e| e.to_string())? {
        return Ok(vec![]);
    }
    let mut output = vec![];
    for entry in fs::read_dir(parent).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            continue;
        }
        let id = entry
            .file_name()
            .into_string()
            .map_err(|_| "invalid watcher filename")?;
        let paths = WatchPaths::open(root, &id)?;
        if paths.spec().is_file() && paths.state().is_file() {
            output.push(paths);
        }
    }
    output.sort_by(|a, b| a.id().cmp(b.id()));
    Ok(output)
}
/// # Errors
/// Returns durable definition and current job state, not a stale prepared wake count.
pub fn details(root: &Path, id: &str) -> Result<serde_json::Value, String> {
    let paths = WatchPaths::open(root, id)?;
    let definition = paths.definition()?;
    let job = if matches!(definition, WatchDefinition::Loop(_)) {
        Some(crate::runner::read_json::<wf_watch::Job>(
            &paths.path().join("job.json"),
        )?)
    } else {
        None
    };
    Ok(
        serde_json::json!({"id":id,"status":status(root,id)?.status,"state":status(root,id)?,"definition":definition,"job":job,"path":paths.path(),"resultPath":paths.result(),"eventsPath":paths.events(),"stderrPath":paths.stderr()}),
    )
}
fn finish(paths: &WatchPaths, end: MonitorEnd) -> Result<(), String> {
    let (status, run_status) = match &end {
        MonitorEnd::Exited { code: Some(0), .. } => ("completed", RunStatus::Completed),
        MonitorEnd::Exited { code, .. } => (
            "failed",
            RunStatus::Failed {
                message: format!("monitor exited {code:?}"),
            },
        ),
        MonitorEnd::TimedOut { .. } => ("timed_out", RunStatus::Stopped),
        MonitorEnd::SuppressedTooManyEvents { .. } => ("suppressed", RunStatus::Stopped),
        MonitorEnd::Cancelled => ("stopped", RunStatus::Stopped),
        MonitorEnd::SessionClosed => ("session_closed", RunStatus::Stopped),
        MonitorEnd::Failed { reason, .. } => (
            "failed",
            RunStatus::Failed {
                message: reason.clone(),
            },
        ),
    };
    write_json(&paths.result(), &end)?;
    if paths.events().is_file() {
        let mut file = OpenOptions::new()
            .append(true)
            .open(paths.events())
            .map_err(|e| e.to_string())?;
        let event = RunEvent::RunFinished {
            status: run_status,
            result: Some(serde_json::to_value(&end).map_err(|e| e.to_string())?),
        };
        serde_json::to_writer(&mut file, &event).map_err(|e| e.to_string())?;
        file.write_all(b"\n").map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
    }
    WatcherState {
        status: status.into(),
        pid: None,
        end: Some(end),
    }
    .save(paths)
}
/// Run only a previously approved definition, under an exclusive worker lease.
/// # Errors
/// Reports absent approval, invalid ownership/specification or persistence failures.
pub async fn run_worker(
    root: &Path,
    id: &str,
    backend: Arc<dyn HostAdminBackend>,
    delivery: Arc<dyn Delivery>,
) -> Result<(), String> {
    let paths = WatchPaths::open(root, id)?;
    let _lease = lease(&paths)?;
    if paths.saved_state()?.status != "approved" {
        return Err("watcher is not approved; no command started".into());
    }
    let approved_hash: String = crate::runner::read_json(&paths.path().join("approval.json"))?;
    if crate::mcp::watch::watch_fingerprint(&paths)? != approved_hash {
        return Err("approved definition changed; no work started".into());
    }
    let definition = paths.definition()?;
    if let WatchDefinition::Loop(job) = definition {
        return loops::run(&paths, job, delivery).await;
    }
    let WatchDefinition::Monitor(spec) = definition else {
        return Err("expected monitor".into());
    };
    if spec.id != id || spec.stderr_path != paths.stderr() {
        return Err("watcher definition paths/id changed".into());
    }
    spec.validate()?;
    if spec.codex_home.canonicalize().map_err(|e| e.to_string())?
        != SessionHost::endpoint(root, &spec.session)?
            .home
            .canonicalize()
            .map_err(|e| e.to_string())?
    {
        return Err("watcher Codex home differs from its host".into());
    }
    WatcherState {
        status: "running".into(),
        pid: Some(std::process::id()),
        end: None,
    }
    .save(&paths)?;
    let cancel = CancellationToken::new();
    let _guard = cancel.clone().drop_guard();
    let stop = async {
        loop {
            if paths.stop_marker().try_exists().unwrap_or(true) {
                cancel.cancel();
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let monitor = async {
        match spec.environment {
            MonitorEnvironment::OutsideSandbox => run_monitor(spec, delivery, cancel.clone()).await,
            MonitorEnvironment::SandboxReadOnly => {
                run_monitor_with_backend(spec, delivery, backend, cancel.clone()).await
            }
        }
    };
    tokio::pin!(monitor);
    tokio::pin!(stop);
    let end = tokio::select! {end=&mut monitor=>end,()=&mut stop=>monitor.await};
    finish(&paths, end)
}
/// Native hidden CLI entry point. Normal tests inject a fake backend/delivery.
/// # Errors
/// Reports missing native Codex or invalid saved approval/state.
pub async fn run_current(root: &Path, id: &str) -> Result<(), String> {
    let paths = WatchPaths::open(root, id)?;
    let definition = paths.definition()?;
    let cwd = match definition {
        WatchDefinition::Monitor(spec) => spec.cwd,
        WatchDefinition::Loop(_) => std::env::current_dir().map_err(|e| e.to_string())?,
    };
    let backend = Arc::new(wf_codex::CodexBackend {
        program: wf_codex::resolve_codex(&wf_codex::Env::current())?,
        cwd,
        run_dir: paths.path().into(),
    });
    let delivery = Arc::new(CodexQueueDelivery::new(root.into(), backend.clone()));
    run_worker(root, id, backend, delivery).await
}
