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

/// Options accepted from a workflow script. Host identities are assigned later.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScriptAgentOptions {
    pub prompt: String,
    pub label: Option<String>,
    pub phase: Option<String>,
    pub schema: Option<Value>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub sandbox: Option<SandboxMode>,
    pub isolation: Option<Isolation>,
    pub stall_ms: Option<u64>,
    pub timeout_ms: Option<u64>,
    pub agent_type: Option<String>,
}

impl From<ScriptAgentOptions> for AgentSpec {
    fn from(options: ScriptAgentOptions) -> Self {
        Self {
            prompt: options.prompt,
            label: options.label,
            phase: options.phase,
            schema: options.schema,
            model: options.model,
            effort: options.effort,
            sandbox: options.sandbox.unwrap_or_default(),
            isolation: options.isolation,
            stall_ms: options.stall_ms,
            timeout_ms: options.timeout_ms,
            agent_type: options.agent_type,
            agent_id: None,
            workflow_child: None,
            resolved_type: None,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentSpec {
    /// Internal trace identity; scripts cannot choose filesystem names.
    #[serde(skip)]
    pub agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_child: Option<String>,
    pub prompt: String,
    pub label: Option<String>,
    pub phase: Option<String>,
    pub schema: Option<Value>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub sandbox: SandboxMode,
    pub isolation: Option<Isolation>,
    pub stall_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    pub agent_type: Option<String>,
    pub resolved_type: Option<ResolvedAgentType>,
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
            workflow_child: None,
            prompt: prompt.into(),
            label: None,
            phase: None,
            schema: None,
            model: None,
            effort: None,
            sandbox: SandboxMode::ReadOnly,
            isolation: None,
            stall_ms: None,
            timeout_ms: None,
            agent_type: None,
            resolved_type: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_commit: Option<String>,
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

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityKind {
    #[default]
    Message,
    Reasoning,
    Plan,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolDetail {
    pub exit_code: Option<i64>,
    pub output_tail: Option<String>,
    pub files: Vec<String>,
    pub truncated: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelDefaults {
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl ModelDefaults {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.model.is_none() && self.effort.is_none()
    }

    /// # Errors
    /// Rejects invalid model or effort overrides.
    pub fn validate(&self) -> Result<(), String> {
        if self.model.as_ref().is_some_and(|model| {
            model.trim().is_empty() || model.len() > 128 || model.chars().any(char::is_control)
        }) {
            return Err("model must be nonempty and contain at most 128 bytes".into());
        }
        if self.effort.as_deref().is_some_and(|effort| {
            !matches!(
                effort,
                "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
            )
        }) {
            return Err("invalid reasoning effort".into());
        }
        Ok(())
    }

    pub fn apply(&self, spec: &mut AgentSpec) {
        if self.model.is_some() {
            spec.model.clone_from(&self.model);
        }
        if self.effort.is_some() {
            spec.effort.clone_from(&self.effort);
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ResolvedAgentType {
    pub name: String,
    pub digest: String,
    pub source: String,
    pub instructions: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTypeDef {
    pub name: String,
    pub description: String,
    pub instructions: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub sandbox: Option<SandboxMode>,
    pub source: String,
    pub digest: String,
}

pub trait AgentTypeRegistry: Send + Sync {
    /// # Errors
    /// Rejects unknown names, invalid definitions and unsafe paths.
    fn resolve(&self, name: &str) -> Result<AgentTypeDef, String>;
}

/// Identity of a static reference at MCP preparation time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceIdentity {
    Resolved { origin: String, digest: String },
    Unavailable,
}

impl SourceIdentity {
    /// # Errors
    /// Rejects a definition that differs from the source shown at preparation.
    pub fn verify(&self, origin: &str, digest: &str) -> Result<(), String> {
        match self {
            Self::Resolved {
                origin: expected_origin,
                digest: expected_digest,
            } if expected_origin == origin && expected_digest == digest => Ok(()),
            _ => Err("static reference changed since workflow preparation".into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    Started {
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effective_model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effective_effort: Option<String>,
    },
    ToolCall {
        name: String,
        status: ToolStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<ToolDetail>,
    },
    Activity {
        #[serde(default)]
        kind: ActivityKind,
        #[serde(default)]
        text: String,
        #[serde(default)]
        truncated: bool,
    },
    ActivityDelta {
        kind: ActivityKind,
        item_id: String,
        delta: String,
    },
    UsageUpdate {
        #[serde(flatten)]
        usage: crate::TokenUsage,
    },
    Tokens {
        #[serde(flatten)]
        usage: crate::TokenUsage,
    },
    Diagnostic {
        message: String,
    },
    Heartbeat,
    Configured {
        overrides: ModelDefaults,
    },
    ApprovalWait {
        pending: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FailureKind {
    #[default]
    Generic,
    Budget,
    RateLimit {
        retry_after_ms: Option<u64>,
    },
    QuotaExhausted,
    /// Provider-confirmed usage limit with an absolute UTC reset timestamp.
    UsageLimit {
        reset_utc_ms: u64,
    },
    Authentication,
    BalanceExhausted,
    SandboxDenied,
    Timeout,
    SchemaInvalid,
}

impl FailureKind {
    fn is_generic(&self) -> bool {
        *self == Self::Generic
    }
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
        #[serde(default, skip_serializing_if = "FailureKind::is_generic")]
        kind: FailureKind,
    },
    Stopped,
}
