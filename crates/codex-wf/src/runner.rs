#[path = "runner_backend.rs"]
mod backend_choice;
#[path = "runner/quota.rs"]
mod quota;
use crate::control;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};
use wf_core::{AgentBackend, EventSink, RunEvent, RunStatus, SourceIdentity};
use wf_engine::{ReusePolicy, RunInput, RunOutput, Scheduler, WorktreeVerifier, run_workflow};
use wf_store::{JournalEntry, RunDir, RunLock, RunSink, read_journal};

pub(crate) fn startup_path(dir: &RunDir) -> PathBuf {
    dir.path().join("starting.json")
}

pub(crate) fn startup_pending(dir: &RunDir) -> bool {
    fs::symlink_metadata(startup_path(dir)).is_ok_and(|metadata| {
        metadata.is_file()
            && metadata.modified().is_ok_and(|stamp| {
                stamp
                    .elapsed()
                    .is_ok_and(|age| age < std::time::Duration::from_secs(10))
            })
    })
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunConfig {
    pub cwd: PathBuf,
    pub args: Value,
    pub budget: Option<u64>,
    pub source_path: Option<PathBuf>,
    #[serde(default)]
    pub source_origin: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) invalidate_repo: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) rerun_agents: Vec<String>,
    #[serde(default, skip_serializing_if = "wf_core::ModelDefaults::is_empty")]
    pub(crate) rerun_override: wf_core::ModelDefaults,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) from_phase: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) invalidate_on_git_change: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) typescript: bool,
    pub max_concurrent: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<wf_core::config::WorkflowConfig>,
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
    DirectThread {
        codex_home: PathBuf,
        thread_id: String,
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
            cwd: if cfg!(windows) {
                wf_store::windows_display_path(&cwd).into_owned()
            } else {
                cwd
            },
            args,
            budget,
            source_path: None,
            source_origin: None,
            invalidate_repo: false,
            rerun_agents: vec![],
            rerun_override: wf_core::ModelDefaults::default(),
            from_phase: None,
            invalidate_on_git_change: false,
            typescript: false,
            max_concurrent: None,
            settings: None,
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

    pub(crate) fn budget_mode(&self) -> wf_core::config::BudgetMode {
        self.settings
            .as_ref()
            .map_or_default(|settings| settings.budget.mode)
    }

    pub(crate) fn override_budget_mode(&mut self, mode: Option<wf_core::config::BudgetMode>) {
        if let (Some(settings), Some(mode)) = (&mut self.settings, mode) {
            settings.budget.mode = mode;
        }
    }

    pub(crate) fn resolve_settings(&mut self, root: &Path) -> Result<(), String> {
        let mut settings = match self.settings.take() {
            Some(settings) => settings,
            None => wf_store::config::load(root, &self.cwd)?,
        };
        if let Some(concurrency) = self.max_concurrent {
            settings.limits.max_concurrent = concurrency;
        }
        settings.validate()?;
        self.settings = Some(settings);
        Ok(())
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<SystemTime>,
}
impl RunnerState {
    /// # Errors
    /// Reports filesystem persistence errors.
    pub fn save(&self, dir: &RunDir) -> Result<(), String> {
        let saved = Self {
            updated_at: Some(SystemTime::now()),
            ..self.clone()
        };
        write_json(&dir.state_path(), &saved)
    }

    fn set_terminal(&mut self, status: &str) {
        self.status = status.into();
        self.pid = None;
        self.endpoint = None;
        self.paused = false;
    }
}

#[derive(Serialize, Deserialize)]
struct DurableResult<T> {
    #[serde(flatten)]
    output: T,
    #[serde(default)]
    revision: Option<u32>,
}

fn finish_event(output: &RunOutput) -> Result<RunEvent, String> {
    let bytes = serde_json::to_vec(&output.result).map_err(|error| error.to_string())?;
    Ok(RunEvent::RunFinished {
        status: output.status.clone(),
        // JSON maps both None and Some(Value::Null) to null, so keep the
        // canonical None form that read_events produces after round-trip.
        result: (bytes.len() <= 64 * 1024 && !output.result.is_null())
            .then(|| output.result.clone()),
    })
}

fn publish_result(
    dir: &RunDir,
    revision: u32,
    output: &RunOutput,
    sink: &dyn EventSink,
) -> Result<(), String> {
    write_json(
        &dir.result_path(),
        &DurableResult {
            output,
            revision: Some(revision),
        },
    )?;
    sink.emit(&finish_event(output)?)
}

pub(crate) fn terminal_status(status: &RunStatus) -> &'static str {
    match status {
        RunStatus::Completed => "completed",
        RunStatus::Failed { .. } => "failed",
        RunStatus::Stopped => "stopped",
        RunStatus::Interrupted => "interrupted",
    }
}

/// Atomically replace a small saved document; readers never see half a JSON value.
/// # Errors
/// Reports serialization or filesystem errors.
pub fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    write_atomic(path, |temp| {
        serde_json::to_writer(temp, value).map_err(|e| e.to_string())
    })
}

pub(crate) fn write_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    write_atomic(path, |temp| {
        temp.write_all(bytes).map_err(|error| error.to_string())
    })
}

fn write_atomic(
    path: &Path,
    write: impl FnOnce(&mut tempfile::NamedTempFile) -> Result<(), String>,
) -> Result<(), String> {
    let parent = path.parent().ok_or("file has no parent")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    write(&mut temp)?;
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

fn reuse_policy(
    dir: &RunDir,
    entries: &[JournalEntry],
    config: &RunConfig,
) -> Result<ReusePolicy, String> {
    let events = wf_store::read_events(dir).map_err(|e| e.to_string())?;
    Ok(ReusePolicy::from_journal_and_events(entries, &events)?
        .with_selection(&config.rerun_agents, config.from_phase.as_deref())?
        .with_verifier(Arc::new(GitVerifier(config.cwd.clone()))))
}

// Keep the borrowed run inputs separate from the owned backend and wake handles.
#[allow(clippy::too_many_arguments)]
async fn prepare_scheduler(
    dir: &RunDir,
    backend: Arc<dyn AgentBackend>,
    config: &RunConfig,
    limits: wf_core::Limits,
    meta: &wf_engine::WorkflowMeta,
    settings: &wf_core::config::WorkflowConfig,
    quota_wake: Arc<dyn wf_engine::QuotaWake>,
    entries: &[JournalEntry],
    sink: &Arc<RunSink>,
) -> Result<Scheduler, String> {
    let repo = Arc::new(
        crate::repo::NativeRepo::new(&config.cwd)?.with_worktrees(dir.path().join("worktrees")),
    );
    let mut scheduler = Scheduler::new(backend, limits, config.budget)?
        .with_budget_mode(config.budget_mode())
        .with_configured_defaults(settings.defaults.clone())
        .with_sink(sink.clone())
        .with_agent_types(agent_registry(dir, config)?, meta.sandbox)
        .with_workflows(child_source(dir, config)?)
        .with_repo_provider(repo.clone())
        .with_cache_warmup(settings.cache_warmup)
        .with_routing_policy(settings.routing_policy.clone())
        .with_quota_wake(quota_wake);
    if config.invalidate_on_git_change || meta.cache_by_repo_state {
        scheduler = scheduler.with_repository_state(repo.fingerprint().await?);
    }
    if !entries.is_empty() {
        scheduler = scheduler.with_reuse(reuse_policy(dir, entries, config)?)?;
    }
    if !config.rerun_override.is_empty() {
        let [target] = config.rerun_agents.as_slice() else {
            return Err("model or effort override requires exactly one selected agent".into());
        };
        scheduler = scheduler.with_rerun_override(target, config.rerun_override.clone())?;
    }
    if config.invalidate_repo {
        scheduler = scheduler.with_invalidated_repo();
    }
    Ok(scheduler)
}

fn append_revision(
    dir: &RunDir,
    entries: &[JournalEntry],
    source: &str,
    sink: &RunSink,
    invalidate_repo: bool,
) -> Result<u32, String> {
    let revisions = entries
        .iter()
        .filter(|e| matches!(e, JournalEntry::ScriptRevision { .. }))
        .count();
    let revision = u32::try_from(revisions)
        .map_err(|e| e.to_string())?
        .checked_add(1)
        .ok_or("revision overflow")?;
    fs::write(dir.path().join(format!("script-{revision}.js")), source)
        .map_err(|e| e.to_string())?;
    sink.record_revision(revision, crate::commands::digest(source.as_bytes()))?;
    if invalidate_repo {
        sink.invalidate_repo()?;
    }
    Ok(revision)
}

struct PreparedInputs {
    sink: Arc<RunSink>,
    config: RunConfig,
    script: wf_engine::ParsedScript,
    source: String,
    entries: Vec<JournalEntry>,
}

async fn load_prepared_inputs(dir: RunDir, lease: RunLock) -> Result<PreparedInputs, String> {
    tokio::task::spawn_blocking(move || {
        let sink = Arc::new(RunSink::open_locked(lease).map_err(|e| e.to_string())?);
        let config = RunConfig::load(&dir)?;
        let source = fs::read_to_string(dir.script_path()).map_err(|e| e.to_string())?;
        let mut script = wf_engine::parse_script_with_hint(&source, config.typescript)
            .map_err(|e| e.to_string())?;
        crate::workflow_policy::apply_invocation_policy(&mut script.meta, &config.args)?;
        let entries = read_journal(dir.journal_path()).map_err(|e| e.to_string())?;
        Ok(PreparedInputs {
            sink,
            config,
            script,
            source,
            entries,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn persist_revision(
    dir: RunDir,
    entries: Vec<JournalEntry>,
    source: String,
    sink: Arc<RunSink>,
    invalidate_repo: bool,
) -> Result<u32, String> {
    tokio::task::spawn_blocking(move || {
        append_revision(&dir, &entries, &source, &sink, invalidate_repo)
    })
    .await
    .map_err(|e| e.to_string())?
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
    execute_inner(dir, backend_choice::Backend::Provided(backend), notifier).await
}

pub(crate) async fn execute_native(
    dir: RunDir,
    backend: wf_codex::CodexBackend,
) -> Result<RunOutput, String> {
    execute_inner(
        dir,
        backend_choice::Backend::Native(backend),
        &crate::notify::QueryNotifier,
    )
    .await
}

// One lease covers preparation, execution, alarm teardown and terminal persistence.
#[allow(clippy::too_many_lines)]
async fn execute_inner(
    dir: RunDir,
    backend: backend_choice::Backend,
    notifier: &dyn crate::notify::FinishNotifier,
) -> Result<RunOutput, String> {
    let lease = RunLock::acquire(&dir).map_err(|e| e.to_string())?;
    let PreparedInputs {
        sink,
        config,
        script,
        source,
        entries,
    } = load_prepared_inputs(dir.clone(), lease).await?;
    let settings = config.settings.clone().unwrap_or_default();
    let limits = run_limits(&settings, config.max_concurrent)?;
    let root_identity = workflow_identity(&config, &source);
    let approvals = backend_choice::approval_gate(&settings.approvals, sink.clone());
    let quota = Arc::new(quota::RunnerQuotaWake::new(
        &dir,
        &config,
        &settings,
        &entries,
        sink.clone(),
    ));
    let backend = backend
        .activate(settings.backend.mode, sink.as_ref(), approvals.clone())
        .await?;
    let run = async {
        let scheduler = prepare_scheduler(
            &dir,
            backend.agent.clone(),
            &config,
            limits.clone(),
            &script.meta,
            &settings,
            quota.clone(),
            &entries,
            &sink,
        )
        .await?;
        let revision = persist_revision(
            dir.clone(),
            entries,
            source,
            sink.clone(),
            config.invalidate_repo,
        )
        .await?;
        let scheduler = Arc::new(scheduler);
        let (mut listener, endpoint) = control::listen(&dir)?;
        let state = Arc::new(std::sync::Mutex::new(RunnerState {
            status: "running".into(),
            pid: Some(std::process::id()),
            paused: false,
            endpoint: Some(endpoint),
            updated_at: None,
        }));
        announce_start(&sink, &dir, &script.meta).await?;
        state
            .lock()
            .map_err(|_| "state lock poisoned")?
            .save(&dir)?;
        let receiver = spawn_vm(
            RunInput {
                root_identity,
                script,
                args: config.args,
                budget_total: config.budget,
                limits,
            },
            scheduler.clone(),
        )?;
        let workflow = wait_vm(
            receiver,
            settings.limits.default_timeout_ms,
            &scheduler,
            sink.as_ref(),
        );
        tokio::pin!(workflow);
        let closing = tokio_util::sync::CancellationToken::new();
        let control = control::serve(
            async || listener.accept().await,
            dir.clone(),
            scheduler.clone(),
            state.clone(),
            approvals,
            closing.clone(),
        );
        tokio::pin!(control);
        let output = tokio::select! {
            biased;
            result=&mut workflow=>{
                closing.cancel();
                let _ = tokio::time::timeout(std::time::Duration::from_millis(250), &mut control).await;
                result
            },
            error=&mut control=>{
                sink.emit_async(RunEvent::Limit { message: format!("control channel unavailable: {}", error.err().unwrap_or_else(||"unexpected end".into())) }).await?;
                workflow.await
            },
        };
        Ok::<_, String>((revision, state, output))
    }
    .await;
    let cleanup = backend.shutdown(sink.as_ref()).await;
    let (revision, state, output) = run?;
    cleanup?;
    let output = persist_result(dir.clone(), revision, output, sink.clone()).await?;
    if matches!(output.status, RunStatus::Completed | RunStatus::Stopped) {
        wf_engine::QuotaWake::cancel(quota.as_ref());
    }
    save_terminal_state(&dir, &state, &output.status)?;
    crate::notify::finish(&dir, &output.status, notifier);
    Ok(output)
}

fn save_terminal_state(
    dir: &RunDir,
    state: &std::sync::Mutex<RunnerState>,
    status: &RunStatus,
) -> Result<(), String> {
    let mut state = state.lock().map_err(|_| "state lock poisoned")?;
    state.set_terminal(terminal_status(status));
    state.save(dir)
}

fn run_limits(
    settings: &wf_core::config::WorkflowConfig,
    max_concurrent: Option<usize>,
) -> Result<wf_core::Limits, String> {
    settings.validate()?;
    let mut limits = settings.engine_limits();
    limits.max_concurrent = max_concurrent.unwrap_or(limits.max_concurrent);
    Ok(limits)
}

fn workflow_identity(config: &RunConfig, source: &str) -> Option<wf_engine::WorkflowIdentity> {
    let origin = config
        .source_path
        .as_ref()
        .map(|path| format!("scriptPath: {}", path.display()))
        .or_else(|| config.source_origin.clone());
    origin.map(|origin| wf_engine::WorkflowIdentity {
        origin,
        digest: crate::commands::digest(source.as_bytes()),
    })
}

async fn announce_start(
    sink: &RunSink,
    dir: &RunDir,
    meta: &wf_engine::WorkflowMeta,
) -> Result<(), String> {
    sink.emit_async(RunEvent::RunStarted {
        run_id: crate::commands::run_id(dir)?,
        name: meta.name.clone(),
        phases: meta.phases.iter().map(|p| p.title.clone()).collect(),
    })
    .await?;
    let warning = dir.path().join("detachment-warning.json");
    if warning.is_file() {
        sink.emit_async(RunEvent::Limit {
            message: read_json(&warning)?,
        })
        .await?;
    }
    Ok(())
}

async fn persist_result(
    dir: RunDir,
    revision: u32,
    output: RunOutput,
    sink: Arc<RunSink>,
) -> Result<RunOutput, String> {
    tokio::task::spawn_blocking(move || {
        publish_result(&dir, revision, &output, sink.as_ref())?;
        Ok(output)
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn wait_vm(
    mut receiver: tokio::sync::oneshot::Receiver<RunOutput>,
    timeout: u64,
    scheduler: &Scheduler,
    sink: &RunSink,
) -> RunOutput {
    let exit = if timeout == 0 {
        receiver.await
    } else {
        tokio::select! {
            biased;
            exit = &mut receiver => exit,
            () = tokio::time::sleep(std::time::Duration::from_millis(timeout)) => {
                let warning = sink.emit_async(RunEvent::Limit { message: format!("workflow wall timeout ({timeout} ms)") }).await;
                scheduler.stop();
                let _ = receiver.await;
                return RunOutput {
                    result: Value::Null,
                    status: RunStatus::Failed { message: warning.err().unwrap_or_else(|| "workflow wall timeout".into()) },
                };
            }
        }
    };
    exit.unwrap_or_else(|error| RunOutput {
        result: Value::Null,
        status: RunStatus::Failed {
            message: format!("workflow worker stopped: {error}"),
        },
    })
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
        state.set_terminal(recover_durable_result(dir)?.unwrap_or("interrupted"));
        if state.updated_at.is_none() {
            state.updated_at = Some(
                fs::metadata(dir.state_path())
                    .and_then(|metadata| metadata.modified())
                    .map_err(|error| error.to_string())?,
            );
        }
        write_json(&dir.state_path(), &state)?;
    }
    Ok(state)
}

fn recover_durable_result(dir: &RunDir) -> Result<Option<&'static str>, String> {
    if !dir.result_path().is_file() || !dir.journal_path().is_file() {
        return Ok(None);
    }
    let saved: DurableResult<RunOutput> = read_json(&dir.result_path())?;
    let Some(revision) = saved.revision else {
        return Ok(None);
    };
    let entries = read_journal(dir.journal_path()).map_err(|error| error.to_string())?;
    let current = entries.iter().rev().find_map(|entry| match entry {
        JournalEntry::ScriptRevision { revision, .. } => Some(*revision),
        _ => None,
    });
    if current != Some(revision) {
        return Ok(None);
    }
    let events = wf_store::read_events(dir).map_err(|error| error.to_string())?;
    let finished = events
        .iter()
        .rev()
        .take_while(|event| !matches!(event, RunEvent::RunStarted { .. }))
        .find(|event| matches!(event, RunEvent::RunFinished { .. }));
    let expected = finish_event(&saved.output)?;
    if let Some(recorded) = finished {
        if *recorded != expected {
            return Err("durable workflow result disagrees with its final event".into());
        }
    } else {
        wf_store::append_event(dir, &expected).map_err(|error| error.to_string())?;
    }
    Ok(Some(terminal_status(&saved.output.status)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Disposable state/lease fixtures and test assertions only.
mod recovery_tests {
    use super::{DurableResult, EventSink, RunEvent, RunOutput, RunStatus};

    #[test]
    fn result_json_is_written_before_run_finished_and_large_payload_omitted_from_events() {
        struct Sink(wf_store::RunDir);
        impl EventSink for Sink {
            fn emit(&self, event: &RunEvent) -> Result<(), String> {
                let saved: DurableResult<RunOutput> = super::read_json(&self.0.result_path())?;
                assert_eq!(saved.revision, Some(1));
                assert_eq!(saved.output.result.as_str().unwrap().len(), 70_000);
                assert!(matches!(event, RunEvent::RunFinished { result: None, .. }));
                Ok(())
            }
        }
        let root = tempfile::tempdir().unwrap();
        let dir = wf_store::RunDir::create(root.path(), "fixture").unwrap();
        let output = RunOutput {
            status: RunStatus::Completed,
            result: serde_json::Value::String("x".repeat(70_000)),
        };
        super::publish_result(&dir, 1, &output, &Sink(dir.clone())).unwrap();
    }

    #[test]
    fn recovery_publishes_the_current_durable_result_once() {
        let root = tempfile::tempdir().unwrap();
        let config = super::RunConfig::new(root.path().into(), serde_json::Value::Null, None);
        let dir = crate::commands::prepare_run(
            root.path(),
            "export const meta={name:'recovery',description:'result recovery'}; return 1;",
            &config,
        )
        .unwrap();
        let sink = wf_store::RunSink::acquire(&dir).unwrap();
        let mut running: super::RunnerState = super::read_json(&dir.state_path()).unwrap();
        running.status = "running".into();
        running.save(&dir).unwrap();
        sink.record_revision(1, "fixture".into()).unwrap();
        sink.emit(&RunEvent::RunStarted {
            run_id: "fixture".into(),
            name: "recovery".into(),
            phases: Vec::new(),
        })
        .unwrap();
        super::write_json(
            &dir.result_path(),
            &DurableResult {
                output: RunOutput {
                    status: RunStatus::Completed,
                    result: serde_json::json!(1),
                },
                revision: Some(1),
            },
        )
        .unwrap();
        drop(sink);
        for _ in 0..2 {
            assert_eq!(super::status(&dir).unwrap().status, "completed");
        }
        assert_eq!(
            wf_store::read_events(&dir)
                .unwrap()
                .iter()
                .filter(|event| matches!(event, RunEvent::RunFinished { .. }))
                .count(),
            1
        );
        let sink = wf_store::RunSink::acquire(&dir).unwrap();
        sink.record_revision(2, "next".into()).unwrap();
        running.paused = true;
        running.save(&dir).unwrap();
        drop(sink);
        let interrupted = super::status(&dir).unwrap();
        assert_eq!(interrupted.status, "interrupted");
        assert!(!interrupted.paused);
    }

    #[test]
    fn recovery_matches_null_result_finish_event_after_json_roundtrip() {
        let root = tempfile::tempdir().unwrap();
        let config = super::RunConfig::new(root.path().into(), serde_json::Value::Null, None);
        let dir = crate::commands::prepare_run(
            root.path(),
            "export const meta={name:'null-recovery',description:'null result'}; return null;",
            &config,
        )
        .unwrap();
        let sink = wf_store::RunSink::acquire(&dir).unwrap();
        let mut running: super::RunnerState = super::read_json(&dir.state_path()).unwrap();
        running.status = "running".into();
        running.save(&dir).unwrap();
        sink.record_revision(1, "fixture".into()).unwrap();
        sink.emit(&RunEvent::RunStarted {
            run_id: "fixture".into(),
            name: "null-recovery".into(),
            phases: Vec::new(),
        })
        .unwrap();
        let output = RunOutput {
            status: RunStatus::Stopped,
            result: serde_json::Value::Null,
        };
        super::publish_result(&dir, 1, &output, &sink).unwrap();
        drop(sink);
        assert_eq!(super::status(&dir).unwrap().status, "stopped");
    }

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
