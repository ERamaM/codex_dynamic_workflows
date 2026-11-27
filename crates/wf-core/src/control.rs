use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum ControlCommand {
    Pause,
    Continue,
    Stop,
    StopAgent {
        id: String,
    },
    RestartAgent {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model_override: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort_override: Option<String>,
    },
    Status,
    RespondApproval {
        request_id: String,
        decision: ApprovalDecision,
    },
    RegisterInteractive {
        client_id: String,
        ttl_secs: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ApprovalDecision {
    ApproveOnce,
    ApproveForAgent,
    Deny { reason: Option<String> },
}

impl ApprovalDecision {
    #[must_use]
    pub fn deny(reason: impl Into<String>) -> Self {
        Self::Deny {
            reason: Some(reason.into()),
        }
    }
}

/// A backend-validated request. Only a sandbox-preserving operation may be approved.
#[derive(Debug, Clone)]
pub struct ApprovalRequest {
    pub agent_id: String,
    pub kind: String,
    pub summary: String,
    pub reuse_key: Option<String>,
    pub blocked: Option<String>,
}

pub trait ApprovalHandler: Send + Sync {
    fn enabled(&self) -> bool {
        true
    }

    fn review(
        &self,
        request: ApprovalRequest,
        cancel: tokio_util::sync::CancellationToken,
    ) -> crate::BackendFuture<'_, ApprovalDecision>;
}
