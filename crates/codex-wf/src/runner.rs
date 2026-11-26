use crate::control;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};
use wf_core::{AgentBackend, EventSink, Limits, RunEvent, RunStatus, SourceIdentity};
use wf_engine::{
    ReusePolicy, RunInput, RunOutput, Scheduler, WorktreeVerifier, parse_script, run_workflow,
};
use wf_store::{JournalEntry, RunDir, RunLock, RunSink, read_journal};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunConfig {
    pub cwd: PathBuf,
    pub args: Value,
    pub budget: Option<u64>,
    pub source_path: Option<PathBuf>,
    #[serde(default)]
    pub source_origin: Option<String>,
    pub max_concurrent: Option<usize>,
    #[serde(default)]
    pub notification_session: Option<wf_watch::SessionRef>,
    #[serde(default)]
    pub(crate) prepared_references: PreparedReferences,
    #[serde(default)]
    pub(crate) owner: Option<WorkflowOwner>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum WorkflowOwner {
    Hosted(wf_watch::SessionRef),
    Direct {
        connection: String,
        thread: Option<String>,
    },
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PreparedReferences {
    pub agent_types: std::collections::BTreeMap<String, SourceIdentity>,
    pub workflows: Vec<(wf_engine::WorkflowRef, SourceIdentity)>,
}
impl RunConfig {
    #[must_use]
    pub fn new(cwd: PathBuf, args: Value, budget: Option<u64>) -> Self {
        Self {
            cwd,
            args,
            budget,
            source_path: None,
            source_origin: None,
            max_concurrent: None,
            notification_session: None,
            prepared_references: PreparedReferences::default(),
            owner: None,
        }
    }
    /// # Errors
    /// Reports missing or invalid saved configuration.
    pub fn load(dir: &RunDir) -> Result<Self, String> {
        read_json(&dir.path().join("run.json"))
    }

    pub(crate) fn is_owned_by(&self, caller: &WorkflowOwner) -> bool {
        if let Some(owner) = &self.owner {
            return owner == caller;
        }
        matches!(caller, WorkflowOwner::Hosted(session) if self.notification_session.as_ref() == Some(session))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerState {
    pub status: String,
    pub pid: Option<u32>,
    pub paused: bool,
    pub endpoint: Option<String>,
}
impl RunnerState {
    /// # Errors
    /// Reports filesystem persistence errors.
    pub fn save(&self, dir: &RunDir) -> Result<(), String> {
        write_json(&dir.state_path(), self)
    }
}

/// Atomically replace a small saved document; readers never see half a JSON value.
/// # Errors
/// Reports serialization or filesystem errors.
pub fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let parent = path.parent().ok_or("file has no parent")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut temp, value).map_err(|e| e.to_string())?;
    temp.flush().map_err(|e| e.to_string())?;
    temp.as_file().sync_all().map_err(|e| e.to_string())?;
    temp.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
/// # Errors
/// Reports missing or invalid JSON files.
pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    serde_json::from_slice(&fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Inspect the kernel lease rather than trusting a possibly recycled PID.
/// # Errors
/// Reports invalid state or an unexpected lock error.
pub fn status(dir: &RunDir) -> Result<RunnerState, String> {
    let mut state: RunnerState = read_json(&dir.state_path())?;
    if matches!(state.status.as_str(), "running" | "paused") {
        match RunLock::acquire(dir) {
            Ok(_lease) => {
                // The runner can finish between our first read and acquiring its
                // lease. Re-read under the lease before classifying it as dead.
                state = recover_unleased(dir)?;
            }
            Err(wf_store::StoreError::AlreadyRunning(_)) => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(state)
}

#[derive(Debug)]
struct GitVerifier(std::path::PathBuf);
impl WorktreeVerifier for GitVerifier {
    fn unchanged(&self, tree: &wf_core::WorktreeInfo) -> bool {
        wf_codex::Worktree::unchanged_in(tree, &self.0)
    }
}

fn reuse_policy(dir: &RunDir, entries: &[JournalEntry], cwd: &Path) -> Result<ReusePolicy, String> {
    let events = wf_store::read_events(dir).map_err(|e| e.to_string())?;
    Ok(ReusePolicy::from_journal_and_events(entries, &events)?
        .with_verifier(Arc::new(GitVerifier(cwd.into()))))
}

/// Run a prepared workflow under an exclusive lease and local control listener.
/// # Errors
/// Reports invalid saved input, a competing runner or persistence/control errors.
pub async fn execute(dir: RunDir, backend: Arc<dyn AgentBackend>) -> Result<RunOutput, String> {
    execute_with_notifier(dir, backend, &crate::notify::QueryNotifier).await
}

/// Run under a lease with an injectable completion transport.
/// # Errors
/// Reports execution/persistence failures; notification failure is diagnostic only.
pub async fn execute_with_notifier(
    dir: RunDir,
    backend: Arc<dyn AgentBackend>,
    notifier: &dyn crate::notify::FinishNotifier,
) -> Result<RunOutput, String> {
    let sink = Arc::new(RunSink::acquire(dir.clone()).map_err(|e| e.to_string())?);
    let config = RunConfig::load(&dir)?;
    let source = fs::read_to_string(dir.script_path()).map_err(|e| e.to_string())?;
    let script = parse_script(&source).map_err(|e| e.to_string())?;
    let entries = read_journal(dir.journal_path()).map_err(|e| e.to_string())?;
    let mut limits = Limits::default();
    if let Some(concurrency) = config.max_concurrent {
        limits.max_concurrent = concurrency;
    }
    let mut scheduler = Scheduler::new(backend, limits.clone(), config.budget)?
        .with_sink(sink.clone())
        .with_agent_types(agent_registry(&dir, &config)?, script.meta.sandbox)
        .with_workflows(child_source(&dir, &config)?);
    if !entries.is_empty() {
        scheduler = scheduler.with_reuse(reuse_policy(&dir, &entries, &config.cwd)?)?;
    }
    let scheduler = Arc::new(scheduler);
    let revisions = entries
        .iter()
        .filter(|e| matches!(e, JournalEntry::ScriptRevision { .. }))
        .count();
    let revision = u32::try_from(revisions)
        .map_err(|e| e.to_string())?
        .checked_add(1)
        .ok_or("revision overflow")?;
    fs::write(dir.path().join(format!("script-{revision}.js")), &source)
        .map_err(|e| e.to_string())?;
    sink.record_revision(revision, crate::commands::digest(source.as_bytes()))?;
    let (listener, endpoint) = control::listen(&dir)?;
    let state = Arc::new(std::sync::Mutex::new(RunnerState {
        status: "running".into(),
        pid: Some(std::process::id()),
        paused: false,
        endpoint: Some(endpoint),
    }));
    sink.emit(&RunEvent::RunStarted {
        run_id: crate::commands::run_id(&dir)?,
        name: script.meta.name.clone(),
        phases: script.meta.phases.iter().map(|p| p.title.clone()).collect(),
    })?;
    let warning = dir.path().join("detachment-warning.json");
    if warning.is_file() {
        sink.emit(&RunEvent::Limit {
            message: read_json(&warning)?,
        })?;
    }
    state
        .lock()
        .map_err(|_| "state lock poisoned")?
        .save(&dir)?;
    let receiver = spawn_vm(
        RunInput {
            script,
            args: config.args,
            budget_total: config.budget,
            limits,
        },
        scheduler.clone(),
    )?;
    let workflow = async {
        receiver.await.unwrap_or_else(|error| RunOutput {
            result: Value::Null,
            status: RunStatus::Failed {
                message: format!("workflow worker stopped: {error}"),
            },
        })
    };
    tokio::pin!(workflow);
    let control = control::serve(listener, dir.clone(), scheduler.clone(), state.clone());
    let output = tokio::select! {
        result=&mut workflow=>result,
        error=control=>{
            scheduler.stop(); let mut result=workflow.await;
            result.status=RunStatus::Failed {message:format!("control server stopped: {}",error.err().unwrap_or_else(||"unexpected end".into()))}; result
        },
    };
    sink.emit(&RunEvent::RunFinished {
        status: output.status.clone(),
        result: Some(output.result.clone()),
    })?;
    write_json(&dir.result_path(), &output)?;
    let mut state = state.lock().map_err(|_| "state lock poisoned")?;
    state.status = match output.status {
        RunStatus::Completed => "completed",
        RunStatus::Failed { .. } => "failed",
        RunStatus::Stopped => "stopped",
        RunStatus::Interrupted => "interrupted",
    }
    .into();
    state.pid = None;
    state.endpoint = None;
    state.paused = false;
    state.save(&dir)?;
    crate::notify::finish(&dir, &output.status, notifier);
    Ok(output)
}

fn agent_registry(dir: &RunDir, config: &RunConfig) -> Result<Arc<wf_store::AgentTypes>, String> {
    let root = dir
        .path()
        .parent()
        .and_then(Path::parent)
        .ok_or("state root missing")?;
    Ok(Arc::new(
        wf_store::AgentTypes::new(
            root.into(),
            config.cwd.clone(),
            crate::embedded::AGENT_TYPES,
        )
        .with_run(dir.path().into())
        .with_expectations(config.prepared_references.agent_types.clone()),
    ))
}
fn child_source(
    dir: &RunDir,
    config: &RunConfig,
) -> Result<Arc<wf_engine::StoredWorkflows>, String> {
    let root = dir
        .path()
        .parent()
        .and_then(Path::parent)
        .ok_or("state root missing")?;
    Ok(Arc::new(
        wf_engine::StoredWorkflows::new(root.into(), config.cwd.clone())
            .with_run(dir.path().into())
            .with_expectations(config.prepared_references.workflows.clone()),
    ))
}

// Keep synchronous JS execution off the IPC executor. QuickJS's interrupt handler
// observes Scheduler::stop from the control thread, including during a busy loop.
fn spawn_vm(
    input: RunInput,
    scheduler: Arc<Scheduler>,
) -> Result<tokio::sync::oneshot::Receiver<RunOutput>, String> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("workflow-vm".into())
        .spawn(move || {
            let output = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(run_workflow(input, scheduler)),
                Err(error) => RunOutput {
                    result: Value::Null,
                    status: RunStatus::Failed {
                        message: format!("workflow runtime: {error}"),
                    },
                },
            };
            let _ = sender.send(output);
        })
        .map_err(|error| format!("cannot start workflow worker: {error}"))?;
    Ok(receiver)
}

fn recover_unleased(dir: &RunDir) -> Result<RunnerState, String> {
    let mut state: RunnerState = read_json(&dir.state_path())?;
    if matches!(state.status.as_str(), "running" | "paused") {
        state.status = "interrupted".into();
        state.pid = None;
        state.endpoint = None;
        state.save(dir)?;
    }
    Ok(state)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Disposable state/lease fixtures and test assertions only.
mod recovery_tests {
    #[test]
    fn lease_recovery_preserves_a_terminal_state_written_after_initial_read() {
        let root = tempfile::tempdir().unwrap();
        let config = super::RunConfig::new(root.path().into(), serde_json::Value::Null, None);
        let dir = crate::commands::prepare_run(
            root.path(),
            "export const meta={name:'race',description:'state race'}; return 1;",
            &config,
        )
        .unwrap();
        let mut previous: super::RunnerState = super::read_json(&dir.state_path()).unwrap();
        previous.status = "running".into();
        previous.save(&dir).unwrap();
        let lease = wf_store::RunLock::acquire(&dir).unwrap();
        let mut final_state = previous.clone();
        final_state.status = "stopped".into();
        final_state.pid = None;
        final_state.endpoint = None;
        final_state.save(&dir).unwrap();
        drop(lease);
        let _lease = wf_store::RunLock::acquire(&dir).unwrap();
        assert_eq!(super::recover_unleased(&dir).unwrap().status, "stopped");
    }
}
