use serde_json::{Value, json};
use wf_core::{AgentOutcome, FailureKind, WorktreeInfo};

/// Fatal failures terminate the run even when the script handles operation errors.
#[derive(Debug)]
pub enum HostError {
    Catchable(String),
    Fatal(String),
}

impl HostError {
    pub(crate) fn message(self) -> String {
        match self {
            Self::Catchable(message) | Self::Fatal(message) => message,
        }
    }
}
#[derive(Debug, Clone, Copy)]
enum FailureReason {
    Failed,
    Stopped,
    Timeout,
    Schema,
    Budget,
    Sandbox,
}

impl FailureReason {
    fn from_kind(kind: FailureKind, message: &str) -> Self {
        match kind {
            FailureKind::Timeout => Self::Timeout,
            FailureKind::SandboxDenied => Self::Sandbox,
            FailureKind::SchemaInvalid => Self::Schema,
            FailureKind::Budget => Self::Budget,
            FailureKind::Generic => Self::from_message(message),
            FailureKind::RateLimit { .. }
            | FailureKind::QuotaExhausted
            | FailureKind::UsageLimit { .. }
            | FailureKind::Authentication
            | FailureKind::BalanceExhausted => Self::Failed,
        }
    }

    fn from_message(message: &str) -> Self {
        if message.contains("timeout") {
            Self::Timeout
        } else if message.contains("schema") || message.contains("JSON validation") {
            Self::Schema
        } else if message.contains("sandbox") {
            Self::Sandbox
        } else {
            Self::Failed
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::Stopped => "stopped",
            Self::Timeout => "timeout",
            Self::Schema => "schema",
            Self::Budget => "budget",
            Self::Sandbox => "sandbox",
        }
    }
}

/// Recorded result of a scheduled or reused agent invocation.
#[derive(Debug)]
pub struct AgentReport {
    value: Value,
    worktree: Option<Value>,
    id: Option<String>,
    tokens: Option<u64>,
    reused: bool,
    error: Option<(FailureReason, String)>,
}

impl AgentReport {
    #[must_use]
    pub fn legacy(value: Value) -> Self {
        let error = value
            .is_null()
            .then(|| (FailureReason::Failed, "agent did not return a value".into()));
        Self {
            value,
            error,
            worktree: None,
            id: None,
            tokens: None,
            reused: false,
        }
    }

    pub(crate) fn from_outcome(
        outcome: &AgentOutcome,
        id: Option<String>,
        tokens: Option<u64>,
        reused: bool,
    ) -> Self {
        let (value, worktree, error) = match outcome {
            AgentOutcome::Completed {
                text,
                value,
                worktree,
            } => (
                value.clone().unwrap_or_else(|| Value::String(text.clone())),
                worktree.as_ref().map(worktree_output),
                None,
            ),
            AgentOutcome::Failed { reason, kind, .. } => (
                Value::Null,
                None,
                Some((FailureReason::from_kind(*kind, reason), reason.clone())),
            ),
            AgentOutcome::Stopped => (
                Value::Null,
                None,
                Some((FailureReason::Stopped, "agent stopped".into())),
            ),
        };
        Self {
            value,
            worktree,
            id,
            tokens,
            reused,
            error,
        }
    }

    pub(crate) fn stopped() -> Self {
        Self::from_outcome(&AgentOutcome::Stopped, None, None, false)
    }

    pub(crate) fn catchable(message: String) -> Self {
        let reason = if message == "token budget exhausted" {
            FailureReason::Budget
        } else {
            FailureReason::from_message(&message)
        };
        let error = Some((reason, message));
        Self {
            value: Value::Null,
            error,
            worktree: None,
            id: None,
            tokens: None,
            reused: false,
        }
    }

    pub(crate) fn conversation_reply(&self) -> (Option<&Value>, bool) {
        (self.error.is_none().then_some(&self.value), self.reused)
    }

    pub(crate) fn into_legacy(self) -> Value {
        match self.worktree {
            Some(worktree) => json!({"result":self.value,"worktree":worktree}),
            None => self.value,
        }
    }

    pub(crate) fn into_json(self) -> Value {
        if let Some((reason, message)) = self.error {
            json!({"ok":false,"error":message,"reason":reason.as_str(),"agentId":self.id})
        } else {
            let mut value = json!({"ok":true,"value":self.value,"agentId":self.id,"tokens":self.tokens,"reused":self.reused});
            if let Some(worktree) = self.worktree {
                value["worktree"] = worktree;
            }
            value
        }
    }
}

#[cfg(test)]
#[test]
fn unrelated_backend_failure_mentioning_budget_is_not_a_budget_limit() {
    let outcome = AgentOutcome::Failed {
        reason: "invalid budget field in the returned document".into(),
        kind: FailureKind::Generic,
        retryable: false,
    };
    assert_eq!(
        AgentReport::from_outcome(&outcome, None, None, false).into_json()["reason"],
        "failed"
    );
}

pub(crate) fn worktree_output(tree: &WorktreeInfo) -> Value {
    json!({"path":tree.path,"branch":tree.branch,"changed":tree.changed})
}
