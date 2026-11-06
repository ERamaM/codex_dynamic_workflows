//! Shared types and process-independent backend boundary.

mod backend;
mod key;
mod limits;
mod types;

pub use backend::AgentBackend;
pub use key::{AgentKey, agent_key};
pub use limits::{Limits, default_concurrency};
pub use types::{
    AgentEvent, AgentOutcome, AgentSpec, Isolation, SandboxMode, ToolStatus, WorktreeInfo,
};

#[cfg(test)]
mod tests;
