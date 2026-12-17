//! The only boundary through which agents run; engines can use in-memory fakes.

use std::{future::Future, pin::Pin};

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{AgentEvent, AgentOutcome, AgentSpec};

pub type BackendFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone)]
pub enum BackendRequest {
    Version,
    RegisterMcp { executable: std::path::PathBuf },
}
#[derive(Debug, Clone)]
pub enum SessionRequest {
    State {
        home: std::path::PathBuf,
        socket: std::path::PathBuf,
        thread_id: String,
    },
    Queue {
        home: std::path::PathBuf,
        socket: std::path::PathBuf,
        thread_id: String,
        message: String,
    },
    DeliverIfIdle {
        home: std::path::PathBuf,
        socket: std::path::PathBuf,
        thread_id: String,
        message: String,
        lease: Option<crate::SessionLease>,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStatus {
    Idle,
    Busy,
    Closed,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionResponse {
    State(SessionStatus),
    Queued,
    Delivered,
    Busy,
    Closed,
    ReadUnavailable(String),
}
#[derive(Debug, Clone)]
pub struct CommandRequest {
    pub program: std::path::PathBuf,
    pub args: Vec<std::ffi::OsString>,
    pub cwd: std::path::PathBuf,
    pub home: std::path::PathBuf,
}
#[derive(Debug, Clone)]
pub struct HostRequest {
    pub supervisor: std::path::PathBuf,
    pub root: std::path::PathBuf,
    pub host_id: String,
    pub home: std::path::PathBuf,
    pub socket: std::path::PathBuf,
    pub cwd: std::path::PathBuf,
    pub model: Option<String>,
    pub prompt: Option<String>,
    pub sandbox: String,
    pub log: std::path::PathBuf,
}
#[derive(Debug, Clone)]
pub enum CommandEvent {
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BackendCapabilities {
    pub sessions: bool,
    pub streaming: bool,
    pub interactive_approvals: bool,
}

#[derive(Debug, Clone)]
pub struct AgentTurn {
    pub prompt: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub schema: Option<serde_json::Value>,
    pub agent_id: Option<String>,
}

pub trait AgentSession: Send + Sync {
    fn send(
        &self,
        turn: AgentTurn,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = AgentOutcome> + Send + '_>>;

    fn close(&self) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>>;

    /// Finalizes isolation after the host validates the last result.
    fn finish(
        &self,
        _successful: bool,
    ) -> BackendFuture<'_, Result<Option<crate::WorktreeInfo>, String>> {
        Box::pin(async move { self.close().await.map(|()| None) })
    }
}

pub trait AgentBackend: Send + Sync {
    /// Configuration hints sampled once by the runner, not effective-model telemetry.
    fn model_defaults(&self) -> Option<crate::ModelDefaults> {
        None
    }
    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities::default()
    }

    fn start_session(
        &self,
        _spec: AgentSpec,
        _cancel: CancellationToken,
    ) -> BackendFuture<'_, Result<Box<dyn AgentSession>, String>> {
        Box::pin(async { Err("backend does not support agent sessions".into()) })
    }

    fn run(
        &self,
        spec: AgentSpec,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = AgentOutcome> + Send + '_>>;

    /// Whether this backend can receive live steering instructions.
    fn supports_steer(&self) -> bool {
        false
    }

    /// Each invocation receives a fresh channel bound to one run attempt, agent and generation.
    fn run_controlled(
        &self,
        spec: AgentSpec,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
        _steering: mpsc::Receiver<crate::SteerRequest>,
    ) -> BackendFuture<'_, AgentOutcome> {
        self.run(spec, events, cancel)
    }
}

pub trait HostAdminBackend: Send + Sync {
    /// Run the interactive CLI through a terminal relay. Never used by the engine.
    ///
    /// # Errors
    /// Returns an error when unsupported or when launching or running the relay fails.
    fn shell(
        &self,
        _python: &std::path::Path,
        _viewer: &std::path::Path,
        _resume: Option<&str>,
    ) -> Result<(), String> {
        Err("backend does not support a terminal relay".into())
    }

    /// Dedicated server supervised by a kernel lease, independent of the frontend process group.
    fn host_server(
        &self,
        _request: HostRequest,
        _cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Option<i32>, String>> + Send + '_>> {
        Box::pin(async { Err("backend does not support a dedicated server".into()) })
    }
    /// A dedicated server and remote native frontend, owned by one launcher.
    fn host(
        &self,
        _request: HostRequest,
    ) -> Pin<Box<dyn Future<Output = Result<Option<i32>, String>> + Send + '_>> {
        Box::pin(async { Err("backend does not support hosted frontends".into()) })
    }
    /// Codex supplies the sandbox for an approved command; no model is invoked.
    /// Engines never call this method.
    fn command(
        &self,
        _request: CommandRequest,
        _events: mpsc::Sender<CommandEvent>,
        _cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Option<i32>, String>> + Send + '_>> {
        Box::pin(async { Err("backend does not support sandboxed monitor commands".into()) })
    }
    /// Dedicated-session transport. Engines never call it; unsupported backends
    /// fail explicitly rather than launching or resuming a session implicitly.
    fn session(
        &self,
        _request: SessionRequest,
    ) -> Pin<Box<dyn Future<Output = Result<SessionResponse, String>> + Send + '_>> {
        Box::pin(async { Err("backend does not support hosted sessions".into()) })
    }
    /// Administrative CLI access shares the same injectable boundary as agents.
    /// Engines never call this method; ordinary fake backends need no processes.
    fn manage(
        &self,
        _request: BackendRequest,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + '_>> {
        Box::pin(async { Err("backend does not support administration".into()) })
    }
}
