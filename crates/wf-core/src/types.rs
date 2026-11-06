//! Serializable agent requests, observations and outcomes.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SandboxMode {
    #[default]
    ReadOnly,
    WorkspaceWrite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Isolation {
    Worktree,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentSpec {
    /// Internal trace identity; scripts cannot choose filesystem names.
    #[serde(skip)]
    pub agent_id: Option<String>,
    pub prompt: String,
    pub label: Option<String>,
    pub phase: Option<String>,
    pub schema: Option<Value>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub sandbox: SandboxMode,
    pub isolation: Option<Isolation>,
    pub stall_ms: Option<u64>,
}

impl Default for AgentSpec {
    fn default() -> Self {
        Self::new("")
    }
}

impl AgentSpec {
    #[must_use]
    pub fn new(prompt: impl Into<String>) -> Self {
        Self {
            agent_id: None,
            prompt: prompt.into(),
            label: None,
            phase: None,
            schema: None,
            model: None,
            effort: None,
            sandbox: SandboxMode::ReadOnly,
            isolation: None,
            stall_ms: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeInfo {
    pub path: PathBuf,
    pub branch: String,
    pub changed: bool,
    /// Content snapshot for conservative reuse; absent in older journals.
    #[serde(default)]
    pub snapshot: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    InProgress,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    Started { session_id: Option<String> },
    ToolCall { name: String, status: ToolStatus },
    Tokens { input: u64, output: u64 },
    Diagnostic { message: String },
    Heartbeat,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentOutcome {
    Completed {
        text: String,
        value: Option<Value>,
        worktree: Option<WorktreeInfo>,
    },
    Failed {
        reason: String,
        retryable: bool,
    },
    Stopped,
}
