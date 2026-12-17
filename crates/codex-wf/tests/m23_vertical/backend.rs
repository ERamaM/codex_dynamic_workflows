//! Deterministic offline `AgentBackend` for the M23-T1 vertical test.

use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use wf_core::{
    AgentBackend, AgentEvent, AgentOutcome, AgentSpec, BackendFuture, FailureKind, RunStatus,
    SteerReceipt, SteerRequest, WorktreeInfo,
};
use wf_store::RunDir;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Control,
    Interrupt,
    Recover,
}

impl Mode {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "control" => Ok(Self::Control),
            "interrupt" => Ok(Self::Interrupt),
            "recover" => Ok(Self::Recover),
            other => Err(format!("unknown M23 backend mode: {other}")),
        }
    }
}

#[derive(Debug)]
pub(super) struct VerticalBackend {
    mode: Mode,
    repo: PathBuf,
    run_dir: PathBuf,
    audit_calls: AtomicUsize,
}

impl VerticalBackend {
    pub(super) fn new(mode: Mode, repo: PathBuf, run_dir: PathBuf) -> Self {
        Self {
            mode,
            repo,
            run_dir,
            audit_calls: AtomicUsize::new(0),
        }
    }
}

pub(super) fn child_entry() -> Result<(), String> {
    let Some(path) = std::env::var_os("M23_CHILD_RUN_DIR") else {
        return Ok(());
    };
    let dir_path = PathBuf::from(path);
    let mode = Mode::parse(&std::env::var("M23_CHILD_MODE").map_err(|error| error.to_string())?)?;
    let state_root = dir_path
        .parent()
        .and_then(|runs| runs.parent())
        .ok_or_else(|| "M23 child run directory has no state root".to_owned())?;
    let run_id = dir_path
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(|| "M23 child run id is not UTF-8".to_owned())?;
    let dir = RunDir::open(state_root, run_id).map_err(|error| error.to_string())?;
    let config = codex_wf::runner::RunConfig::load(&dir)?;
    let backend = Arc::new(VerticalBackend::new(
        mode,
        config.cwd,
        dir.path().to_path_buf(),
    ));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    let output = runtime.block_on(codex_wf::runner::execute(dir, backend))?;
    let status = output.status;
    if status == RunStatus::Completed {
        Ok(())
    } else {
        Err(format!("M23 child ended with {status:?}"))
    }
}

impl AgentBackend for VerticalBackend {
    fn supports_steer(&self) -> bool {
        true
    }

    fn run(
        &self,
        spec: AgentSpec,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
    ) -> BackendFuture<'_, AgentOutcome> {
        Box::pin(async move { self.execute(spec, events, cancel, None).await })
    }

    fn run_controlled(
        &self,
        spec: AgentSpec,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
        steering: mpsc::Receiver<SteerRequest>,
    ) -> BackendFuture<'_, AgentOutcome> {
        Box::pin(async move { self.execute(spec, events, cancel, Some(steering)).await })
    }
}

impl VerticalBackend {
    async fn execute(
        &self,
        spec: AgentSpec,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
        steering: Option<mpsc::Receiver<SteerRequest>>,
    ) -> AgentOutcome {
        let label = spec.label.clone().unwrap_or_default();
        match label.as_str() {
            "Patch" => self.patch(spec, events, cancel, steering).await,
            "Review patch" | "Review audit" => completed(&json!({
                "approved": true,
                "reason": "independent verification passed",
            })),
            "Audit" => self.audit(),
            other => failed(&format!("unexpected M23 agent label: {other}")),
        }
    }

    async fn patch(
        &self,
        spec: AgentSpec,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
        steering: Option<mpsc::Receiver<SteerRequest>>,
    ) -> AgentOutcome {
        let _ = events
            .send(AgentEvent::Started {
                session_id: None,
                effective_model: None,
                effective_effort: None,
            })
            .await;
        let Some(mut steering) = steering else {
            return failed("M23 patch agent requires a steering channel");
        };
        let received = tokio::select! {
            () = cancel.cancelled() => return AgentOutcome::Stopped,
            result = tokio::time::timeout(Duration::from_secs(20), steering.recv()) => result,
        };
        let Ok(Some(request)) = received else {
            return failed("M23 patch agent received no correction");
        };
        let correction = request.message.trim().to_owned();
        if correction.is_empty() || correction.chars().any(char::is_control) {
            let _ = request.reply.send(SteerReceipt::Rejected);
            return failed("M23 patch correction is invalid");
        }
        if request.reply.send(SteerReceipt::Accepted).is_err() {
            return AgentOutcome::Stopped;
        }
        match self.write_worktree(&spec, &correction) {
            Ok(worktree) => AgentOutcome::Completed {
                text: format!("patch prepared for {correction}"),
                value: None,
                worktree: Some(worktree),
            },
            Err(error) => failed(&error),
        }
    }

    fn write_worktree(&self, spec: &AgentSpec, correction: &str) -> Result<WorktreeInfo, String> {
        let run_id = self
            .run_dir
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or("M23 run id missing")?;
        let agent_id = spec.agent_id.as_deref().unwrap_or("agent");
        let path = self
            .run_dir
            .join("worktrees")
            .join(format!("tree-{agent_id}"));
        let branch = format!("codex-wf/{run_id}/{agent_id}");
        let worktree = wf_codex::Worktree::create_named(&self.repo, &path, &branch)?;
        let file = worktree.path().join("src").join("value.txt");
        let parent = file.parent().ok_or("M23 patch file has no parent")?;
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        std::fs::write(&file, format!("value = \"{correction}\"\n"))
            .map_err(|error| error.to_string())?;
        worktree.finish()
    }

    fn audit(&self) -> AgentOutcome {
        let call = self.audit_calls.fetch_add(1, Ordering::SeqCst);
        if self.mode != Mode::Recover && call == 0 {
            let delay = if self.mode == Mode::Control {
                1_200
            } else {
                300_000
            };
            return AgentOutcome::Failed {
                reason: "simulated provider usage limit".into(),
                retryable: false,
                kind: FailureKind::UsageLimit {
                    reset_utc_ms: unix_ms().saturating_add(delay),
                },
            };
        }
        let audit = json!({
            "inspected": ["src/value.txt"],
            "findings": [],
            "testsPassed": true,
            "sampled": false,
        });
        completed(&json!({
            "result": audit.to_string(),
            "evidence": ["isolated patch verified"],
        }))
    }
}

fn completed(value: &Value) -> AgentOutcome {
    AgentOutcome::Completed {
        text: value.to_string(),
        value: None,
        worktree: None,
    }
}

fn failed(reason: &str) -> AgentOutcome {
    AgentOutcome::Failed {
        reason: reason.to_owned(),
        kind: FailureKind::Generic,
        retryable: false,
    }
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}
