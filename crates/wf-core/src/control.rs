use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;

use crate::HostRead;

/// Maximum accepted steer message size in UTF-8 bytes.
pub const MAX_STEER_MESSAGE_BYTES: usize = 8192;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum ControlCommand {
    Pause,
    Continue,
    Stop,
    InspectAgent {
        id: String,
        generation: u32,
    },
    StopAgent {
        id: String,
        generation: u32,
    },
    RestartAgent {
        id: String,
        generation: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model_override: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort_override: Option<String>,
    },
    SteerAgent {
        id: String,
        generation: u32,
        message: String,
    },
    Status,
    RespondApproval {
        client_id: String,
        request_id: String,
        decision: ApprovalDecision,
    },
    RegisterInteractive {
        client_id: String,
        ttl_secs: u64,
    },
}

impl fmt::Debug for ControlCommand {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pause => formatter.write_str("Pause"),
            Self::Continue => formatter.write_str("Continue"),
            Self::Stop => formatter.write_str("Stop"),
            Self::Status => formatter.write_str("Status"),
            Self::InspectAgent { id, generation } => formatter
                .debug_struct("InspectAgent")
                .field("id", id)
                .field("generation", generation)
                .finish(),
            Self::StopAgent { id, generation } => formatter
                .debug_struct("StopAgent")
                .field("id", id)
                .field("generation", generation)
                .finish(),
            Self::RestartAgent {
                id,
                generation,
                model_override,
                effort_override,
            } => formatter
                .debug_struct("RestartAgent")
                .field("id", id)
                .field("generation", generation)
                .field("model_override", model_override)
                .field("effort_override", effort_override)
                .finish(),
            Self::SteerAgent { id, generation, .. } => formatter
                .debug_struct("SteerAgent")
                .field("id", id)
                .field("generation", generation)
                .field("message", &"<redacted>")
                .finish(),
            Self::RespondApproval {
                client_id: _,
                request_id,
                decision,
            } => formatter
                .debug_struct("RespondApproval")
                .field("request_id", request_id)
                .field("decision", decision)
                .finish(),
            Self::RegisterInteractive {
                client_id: _,
                ttl_secs,
            } => formatter
                .debug_struct("RegisterInteractive")
                .field("client_id", &"<redacted>")
                .field("ttl_secs", ttl_secs)
                .finish(),
        }
    }
}

/// # Errors
/// Rejects empty or oversized steer text without echoing its contents.
pub fn validate_steer_message(message: &str) -> Result<(), String> {
    if message.is_empty() || message.len() > MAX_STEER_MESSAGE_BYTES {
        return Err(format!(
            "steer message must contain 1 to {MAX_STEER_MESSAGE_BYTES} UTF-8 bytes"
        ));
    }
    Ok(())
}

/// A direct instruction delivered once to the active backend attempt.
pub struct SteerRequest {
    pub message: String,
    pub reply: tokio::sync::oneshot::Sender<SteerReceipt>,
}

impl fmt::Debug for SteerRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SteerRequest")
            .field("message", &"<redacted>")
            .field("reply", &"oneshot")
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SteerReceipt {
    Accepted,
    Unsupported,
    Uncertain,
    Rejected,
}

impl SteerReceipt {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Unsupported => "unsupported",
            Self::Uncertain => "uncertain",
            Self::Rejected => "rejected",
        }
    }
}

/// Public agent status with no transcript or prompt text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentStatus {
    pub id: String,
    pub generation: u32,
    pub state: String,
    pub phase: Option<String>,
    pub activity: Option<String>,
    pub can_steer: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteerResponse {
    #[serde(flatten)]
    pub agent: AgentStatus,
    pub status: SteerReceipt,
}

/// Private durable audit: only a message digest and receipt are recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlAudit {
    pub agent_id: String,
    pub generation: u32,
    pub action: String,
    pub message_sha256: Option<String>,
    pub receipt: String,
}

const AUDIT_ENVELOPE_TYPE: &str = "control_audit";
const AUDIT_VERSION: u64 = 1;

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}

fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

impl ControlAudit {
    #[must_use]
    pub fn invalidates_reuse(&self) -> bool {
        matches!(self.action.as_str(), "restart" | "steer")
            && matches!(self.receipt.as_str(), "accepted" | "uncertain")
    }

    /// # Errors
    /// Reports serialization failures while constructing the private journal record.
    pub fn to_host_read(&self) -> Result<HostRead, String> {
        let audit = serde_json::to_vec(self).map_err(|error| error.to_string())?;
        let key = digest(&audit);
        let envelope = serde_json::json!({
            "type": AUDIT_ENVELOPE_TYPE,
            "version": AUDIT_VERSION,
            "audit": self,
        });
        let result: Result<serde_json::Value, String> = Ok(envelope);
        let payload = serde_json::to_vec(&result).map_err(|error| error.to_string())?;
        Ok(HostRead {
            key,
            occurrence: 0,
            sha256: digest(&payload),
            result,
        })
    }

    /// Recognize an audit record stored in the reserved occurrence-zero slot.
    /// # Errors
    /// Rejects a corrupted occurrence-zero record instead of treating it as a repository read.
    pub fn from_host_read(read: &HostRead) -> Result<Option<Self>, String> {
        if read.occurrence != 0 {
            return Ok(None);
        }
        let value = read
            .result
            .as_ref()
            .map_err(|_| "invalid control audit record".to_owned())?;
        if value.get("type").and_then(serde_json::Value::as_str) != Some(AUDIT_ENVELOPE_TYPE)
            || value.get("version").and_then(serde_json::Value::as_u64) != Some(AUDIT_VERSION)
        {
            return Err("invalid control audit record".into());
        }
        let audit_value = value
            .get("audit")
            .cloned()
            .ok_or_else(|| "invalid control audit record".to_owned())?;
        let audit: Self =
            serde_json::from_value(audit_value).map_err(|_| "invalid control audit record")?;
        let audit_bytes = serde_json::to_vec(&audit).map_err(|error| error.to_string())?;
        let payload = serde_json::to_vec(&read.result).map_err(|error| error.to_string())?;
        if read.key != digest(&audit_bytes) || read.sha256 != digest(&payload) {
            return Err("invalid control audit record".into());
        }
        Ok(Some(audit))
    }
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
