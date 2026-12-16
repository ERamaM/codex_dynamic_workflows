//! Simulated app-server protocol and socket-policy analysis for M14.5 T4.
use serde::{Deserialize, Serialize};
use wf_codex::simulation::SimulationReport;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::struct_excessive_bools)] // Independent simulation assertions are part of the report contract.
pub struct SimulationSummary {
    pub initialized: bool,
    pub server_version: String,
    pub thread_ownership_enforced: bool,
    pub foreign_session_rejected: bool,
    pub foreign_rejection_message: Option<String>,
    pub steer_supported: bool,
    pub notifications_delivered: Vec<String>,
    pub cross_session_notifications: usize,
    pub session_isolation: bool,
    pub private_server: bool,
    pub auto_connect_discovered_sockets: bool,
}

impl From<SimulationReport> for SimulationSummary {
    fn from(report: SimulationReport) -> Self {
        Self {
            initialized: report.initialized,
            server_version: report.server_version,
            thread_ownership_enforced: report.thread_ownership_enforced,
            foreign_session_rejected: report.foreign_session_rejected,
            foreign_rejection_message: report.foreign_rejection_message,
            steer_supported: report.steer_supported,
            notifications_delivered: report.notifications_delivered,
            cross_session_notifications: report.cross_session_notifications,
            session_isolation: report.session_isolation,
            private_server: report.private_server,
            auto_connect_discovered_sockets: report.auto_connect_discovered_sockets,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolFinding {
    pub documented: bool,
    pub safe_identity_binding: bool,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocketPolicy {
    pub keep_private_server: bool,
    pub auto_connect_discovered_sockets: bool,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerAndEventsReport {
    pub simulation: SimulationSummary,
    pub agents: ProtocolFinding,
    pub hooks: ProtocolFinding,
    pub socket_policy: SocketPolicy,
}

/// Run the simulated app-server rehearsal and record protocol/socket limitations.
///
/// # Errors
/// Reports a failed simulated handshake, ownership check or cleanup.
pub async fn run_server_probe() -> Result<ServerAndEventsReport, String> {
    let simulation = wf_codex::simulation::run_probe().await?.into();
    Ok(ServerAndEventsReport {
        simulation,
        agents: ProtocolFinding {
            documented: false,
            safe_identity_binding: false,
            summary: "The simulated app-server protocol documents initialize, thread/start, turn/start, turn/steer and notifications; no public /agents RPC is documented, so /agents remains unsupported and is not used for integration.".into(),
        },
        hooks: ProtocolFinding {
            documented: true,
            safe_identity_binding: false,
            summary: "Hooks exist as client-side lifecycle callbacks that require explicit user trust. They are not a safe automatic identity binding; M14.5 keeps the private server model without installing or trusting hooks.".into(),
        },
        socket_policy: SocketPolicy {
            keep_private_server: true,
            auto_connect_discovered_sockets: false,
            summary: "The app-server runs on a per-launch private socket. Without a proven secure binding, the probe never scans for or connects to sockets found in the environment.".into(),
        },
    })
}
