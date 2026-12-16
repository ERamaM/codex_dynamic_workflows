//! Capability-first integration matrix and conservative recommendation for M14.5 T5.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EvidenceStatus {
    Supported,
    Unsupported,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatrixCell {
    pub status: EvidenceStatus,
    pub evidence: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatrixRow {
    pub client: String,
    pub cells: BTreeMap<String, MatrixCell>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecisionMatrix {
    pub schema_version: u32,
    pub rows: Vec<MatrixRow>,
    pub recommendation: Vec<String>,
    pub commands: Vec<String>,
    pub discard_conditions: Vec<String>,
    pub manual_path: Vec<String>,
}

const COLUMNS: [&str; 8] = [
    "transport",
    "text",
    "progress",
    "form",
    "browser",
    "card",
    "listing",
    "control",
];

fn cell(status: EvidenceStatus, evidence: &str) -> MatrixCell {
    MatrixCell {
        status,
        evidence: evidence.into(),
        version: env!("CARGO_PKG_VERSION").into(),
    }
}

fn unknown_row(client: &str, evidence: &str) -> MatrixRow {
    let cells = COLUMNS
        .iter()
        .map(|column| {
            (
                (*column).to_owned(),
                cell(EvidenceStatus::Unknown, evidence),
            )
        })
        .collect();
    MatrixRow {
        client: client.into(),
        cells,
    }
}

#[must_use]
#[allow(clippy::too_many_lines)] // The matrix is a single declarative table of evidence.
pub fn default_matrix() -> DecisionMatrix {
    let version = env!("CARGO_PKG_VERSION");
    let mut offline = BTreeMap::new();
    offline.insert(
        "transport".into(),
        cell(
            EvidenceStatus::Supported,
            "Offline in-memory MCP probe over the compiled router; no external process.",
        ),
    );
    offline.insert(
        "text".into(),
        cell(
            EvidenceStatus::Supported,
            "workflow_probe discovery, dry_run, status, result; manual panel fallback.",
        ),
    );
    offline.insert(
        "progress".into(),
        cell(
            EvidenceStatus::Unknown,
            "Notification emitted with progressToken; client visibility remains unknown without acknowledgement.",
        ),
    );
    offline.insert(
        "form".into(),
        cell(
            EvidenceStatus::Unknown,
            "Workflow requests start without forms; hosted watch approvals were not part of this probe.",
        ),
    );
    offline.insert(
        "browser".into(),
        cell(
            EvidenceStatus::Unknown,
            "Loopback server and origin rejection verified offline; native browser rendering/interaction not verified.",
        ),
    );
    offline.insert(
        "card".into(),
        cell(
            EvidenceStatus::Unknown,
            "Minimal MCP Apps resource and text fallback exist; no renderer capability observed in a native client.",
        ),
    );
    offline.insert(
        "listing".into(),
        cell(
            EvidenceStatus::Supported,
            "workflow_list returned exactly one run after a discarded launch response.",
        ),
    );
    offline.insert(
        "control".into(),
        cell(
            EvidenceStatus::Supported,
            "pause, continue and stop exercised through workflow_control with a fake backend.",
        ),
    );
    let unsupported_wsl = format!(
        "Portable code shares the v2 router, but no isolated native WSL client observation was collected for version {version}."
    );
    DecisionMatrix {
        schema_version: 1,
        rows: vec![
            MatrixRow {
                client: "offline-router".into(),
                cells: offline,
            },
            unknown_row("cli-windows", "No native Windows client observation. See offline-router for server capabilities."),
            unknown_row("cli-wsl", &unsupported_wsl),
            unknown_row(
                "desktop",
                "No desktop client protocol snapshot or renderer observation was collected in this offline probe.",
            ),
            unknown_row(
                "ide-extension",
                "No IDE extension client protocol snapshot or webview interaction was collected in this offline probe.",
            ),
        ],
        recommendation: vec![
            "Use the v2 MCP text surface (workflow_run, workflow_control, workflow_wait, workflow_result, workflow_list) as the default capability path at version 0.1.0.".into(),
            "Keep visual presentation optional: advertise the minimal MCP Apps card with a text fallback, and mark visual support only after renderer negotiation plus demonstrated open, interaction and close.".into(),
            "Keep the app-server private and manual browser loopback opt-in; do not open windows automatically and never send a tokenized URL to the model.".into(),
        ],
        commands: vec![
            "cargo test -p codex-wf --test integration_viability --offline --locked".into(),
            "codex-wf doctor --integration-json".into(),
            "codex-wf doctor --integration-json --integration-input <synthetic-tools-list.json>".into(),
        ],
        discard_conditions: vec![
            "Discard automatic browser or card surfaces if renderer negotiation or demonstrated interaction is absent; keep text fallback.".into(),
            "Discard automatic connection to discovered app-server sockets until a secure binding is demonstrated.".into(),
            "Discard any design that requires a token or absolute home path in model-visible output.".into(),
        ],
        manual_path: vec![
            "Run `codex-wf ui <runId> --port 0` explicitly and open the printed loopback URL locally; the token stays in local stdout. Use the printed text command if a window cannot open.".into(),
            "Run `codex-wf watch <runId>` for the terminal panel; closing it never cancels the runner.".into(),
            "Use workflow_status/workflow_result and workflow_control from the conversation when no renderer is available.".into(),
        ],
    }
}
