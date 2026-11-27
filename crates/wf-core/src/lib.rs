//! Shared types and process-independent backend boundary.

mod backend;
mod control;
pub use control::ControlCommand;
mod events;
mod key;
mod limits;
mod types;

pub use backend::{
    AgentBackend, BackendRequest, CommandEvent, CommandRequest, HostRequest, SessionRequest,
    SessionResponse, SessionStatus,
};
pub use events::{EventSink, HostRead, PersistFuture, RunEvent, RunStatus};

#[cfg(feature = "test-support")]
pub mod fake;
pub use key::{AgentKey, agent_key, agent_key_with_repo};
pub use limits::{Limits, default_concurrency};
pub use types::{
    ActivityKind, AgentEvent, AgentOutcome, AgentSpec, AgentTypeDef, AgentTypeRegistry,
    FailureKind, Isolation, ModelDefaults, ResolvedAgentType, SandboxMode, ScriptAgentOptions,
    SourceIdentity, ToolDetail, ToolStatus, WorktreeInfo,
};

#[cfg(test)]
mod tests;

pub mod config;
