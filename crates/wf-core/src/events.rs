//! Durable, terminal-independent workflow observations.
use crate::{AgentEvent, AgentKey, AgentOutcome, AgentSpec};
use std::{future::Future, pin::Pin};

pub type PersistFuture<'a> = Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;

pub trait EventSink: Send + Sync {
    /// # Errors
    /// Returns a persistence error; callers must fail rather than lose events.
    fn emit(&self, event: &RunEvent) -> Result<(), String>;

    fn emit_async(&self, event: RunEvent) -> PersistFuture<'_> {
        Box::pin(async move { self.emit(&event) })
    }

    fn record_host_read_async(&self, read: HostRead) -> PersistFuture<'_> {
        Box::pin(async move { self.record_host_read(&read) })
    }

    /// # Errors
    /// Reports inability to persist a deterministic repository observation.
    fn record_host_read(&self, _read: &HostRead) -> Result<(), String> {
        Err("event sink cannot persist repository reads".into())
    }
}
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostRead {
    pub key: String,
    pub occurrence: u32,
    pub sha256: String,
    pub result: Result<Value, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunStatus {
    Completed,
    Failed { message: String },
    Stopped,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunEvent {
    Paused {
        paused: bool,
    },
    RunStarted {
        run_id: String,
        name: String,
        phases: Vec<String>,
    },
    Phase {
        title: String,
    },
    AgentStarted {
        id: String,
        key: AgentKey,
        // Indirection bounds the event enum as role instructions add metadata;
        // serde preserves the previous JSON object representation.
        spec: Box<AgentSpec>,
        attempt: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        defaults: Option<crate::ModelDefaults>,
    },
    AgentUpdate {
        id: String,
        event: AgentEvent,
    },
    AgentFinished {
        id: String,
        outcome: AgentOutcome,
    },
    AgentReused {
        id: String,
        key: AgentKey,
        outcome: AgentOutcome,
    },
    ChildStarted {
        id: String,
        parent_child_id: Option<String>,
        name: String,
        depth: usize,
    },
    ChildFinished {
        id: String,
        parent_child_id: Option<String>,
        name: String,
        depth: usize,
        status: RunStatus,
    },
    Retry {
        id: String,
        attempt: u32,
        reason: String,
    },
    Log {
        message: String,
    },
    Limit {
        message: String,
    },
    ApprovalRequested {
        request_id: String,
        agent_id: String,
        kind: String,
        summary: String,
        expires_in_secs: u64,
        #[serde(default)]
        allow_for_agent: bool,
    },
    ApprovalResolved {
        request_id: String,
        agent_id: String,
        decision: crate::ApprovalDecision,
    },
    RunFinished {
        status: RunStatus,
        result: Option<Value>,
    },
}
