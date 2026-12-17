//! Offline visual probes for the loopback dashboard and the minimal MCP Apps card.
use crate::commands::ui::{Controls, RunningUi, start_probe};
use crate::runner::RunnerState;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use wf_core::{BackendFuture, ControlCommand, RunEvent};
use wf_store::RunDir;

pub const UI_RESOURCE_URI: &str = "ui://codex-wf/run-card";
pub const UI_RESOURCE_MIME: &str = "text/html;profile=mcp-app";
const CARD_TEMPLATE: &str = include_str!("../../../../assets/ui/mcp-app-card.html");
const HTTP_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VisualStatus {
    Supported,
    Unsupported,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::struct_excessive_bools)] // Independent visual evidence flags are part of the probe contract.
pub struct UiEvidence {
    pub renderer_negotiated: bool,
    pub interaction_demonstrated: bool,
    pub opened: bool,
    pub closed: bool,
}

#[must_use]
pub fn classify_visual(declared: bool, evidence: &UiEvidence) -> VisualStatus {
    if !declared || !evidence.renderer_negotiated {
        return VisualStatus::Unsupported;
    }
    if !evidence.interaction_demonstrated || !evidence.opened || !evidence.closed {
        return VisualStatus::Unknown;
    }
    VisualStatus::Supported
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpAppNegotiation {
    pub renderer: bool,
    pub mode: String,
    pub resource_uri: String,
    pub mime_type: String,
    pub text_fallback: String,
    pub model_visible_url: String,
}

#[must_use]
pub fn negotiate_mcp_app(client_capabilities: &Value) -> McpAppNegotiation {
    let renderer = client_capabilities
        .get("extensions")
        .and_then(|extensions| extensions.get("io.modelcontextprotocol/ui"))
        .and_then(|ui| ui.get("mimeTypes"))
        .and_then(Value::as_array)
        .is_some_and(|mime_types| {
            mime_types
                .iter()
                .any(|mime| mime.as_str() == Some(UI_RESOURCE_MIME))
        });
    McpAppNegotiation {
        renderer,
        mode: if renderer { "mcp-app" } else { "text-fallback" }.into(),
        resource_uri: UI_RESOURCE_URI.into(),
        mime_type: UI_RESOURCE_MIME.into(),
        text_fallback: "Workflow status and controls are available as text through workflow_status, workflow_control and workflow_result.".into(),
        model_visible_url: if renderer {
            UI_RESOURCE_URI.into()
        } else {
            String::new()
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpAppResource {
    pub uri: String,
    pub name: String,
    pub mime_type: String,
    pub html: String,
    pub text_fallback: String,
    pub metadata: Value,
}

fn escape_html(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

/// Build the minimal text-backed card resource without model-visible secrets.
///
/// # Errors
/// Rejects empty or oversized card fields.
pub fn card_resource(title: &str, status: &str, summary: &str) -> Result<McpAppResource, String> {
    if title.is_empty()
        || title.len() > 512
        || status.is_empty()
        || status.len() > 128
        || summary.len() > 4096
    {
        return Err("card fields are empty or exceed their bounds".into());
    }
    let text_fallback = format!(
        "{title}\nStatus: {status}\n{summary}\nControls remain available through workflow_control (pause, continue, stop) and workflow_status detail."
    );
    let html = CARD_TEMPLATE
        .replace("{{TITLE}}", &escape_html(title))
        .replace("{{STATUS}}", &escape_html(status))
        .replace("{{SUMMARY}}", &escape_html(summary))
        .replace("{{FALLBACK}}", &escape_html(&text_fallback));
    Ok(McpAppResource {
        uri: UI_RESOURCE_URI.into(),
        name: "codex-wf-run-card".into(),
        mime_type: UI_RESOURCE_MIME.into(),
        html,
        text_fallback,
        metadata: json!({
            "ui": {
                "prefersBorder": true,
                "csp": {"connectDomains": [], "resourceDomains": []}
            }
        }),
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiTimings {
    pub open_ms: f64,
    pub interaction_ms: f64,
    pub close_ms: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::struct_excessive_bools)] // Independent visual probe assertions are part of the report contract.
pub struct UiProbeReport {
    pub mode: String,
    pub model_url: String,
    pub manual_viewer: String,
    pub synthetic_data: bool,
    pub origin_rejected: bool,
    pub origin_status: String,
    pub no_renderer_fallback: bool,
    pub timings: UiTimings,
    pub viewer_closed: bool,
    pub token_leaked: bool,
}

struct SyntheticControls {
    commands: Mutex<Vec<ControlCommand>>,
}

impl Controls for SyntheticControls {
    fn send(&self, command: ControlCommand) -> BackendFuture<'_, Result<Value, String>> {
        Box::pin(async move {
            match self.commands.lock() {
                Ok(mut commands) => {
                    commands.push(command);
                    Ok(json!({"status":"synthetic"}))
                }
                Err(_) => Err("synthetic controls poisoned".into()),
            }
        })
    }
}

pub struct DemoServer {
    _root: tempfile::TempDir,
    state_root: PathBuf,
    running: Option<RunningUi>,
}

impl std::fmt::Debug for DemoServer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DemoServer")
            .field("running", &self.running.is_some())
            .finish_non_exhaustive()
    }
}

impl DemoServer {
    #[must_use]
    pub fn address(&self) -> SocketAddr {
        self.running.as_ref().map_or_else(
            || SocketAddr::from(([127, 0, 0, 1], 0)),
            |running| running.address,
        )
    }

    fn token(&self) -> &str {
        self.running
            .as_ref()
            .map_or("", |running| running.token.as_str())
    }

    #[must_use]
    pub fn model_url(&self) -> String {
        self.running
            .as_ref()
            .map_or_else(String::new, RunningUi::model_url)
    }

    #[must_use]
    pub fn state_root(&self) -> &Path {
        &self.state_root
    }

    /// # Errors
    /// Reports a failed server shutdown.
    pub async fn shutdown(mut self) -> Result<(), String> {
        if let Some(running) = self.running.take() {
            running.shutdown().await?;
        }
        Ok(())
    }
}

/// Start a loopback dashboard with one synthetic run and manual viewer fallback.
///
/// # Errors
/// Reports fixture, bind or server startup failures.
pub async fn start_demo() -> Result<DemoServer, String> {
    let root = tempfile::tempdir().map_err(|error| error.to_string())?;
    let state_root = root.path().join("state");
    std::fs::create_dir_all(&state_root).map_err(|error| error.to_string())?;
    let dir = RunDir::create(&state_root, "ui-probe").map_err(|error| error.to_string())?;
    RunnerState {
        status: "completed".into(),
        paused: false,
        pid: None,
        endpoint: None,
        updated_at: None,
    }
    .save(&dir)?;
    wf_store::append_event(
        &dir,
        &RunEvent::Phase {
            title: "Synthetic phase".into(),
        },
    )
    .map_err(|error| error.to_string())?;
    wf_store::append_event(
        &dir,
        &RunEvent::Log {
            message: "Synthetic event for the local UI fixture".into(),
        },
    )
    .map_err(|error| error.to_string())?;
    crate::runner::write_json(
        &dir.result_path(),
        &json!({"status":{"type":"completed"},"result":{"summary":"Synthetic result"}}),
    )?;
    let controls = Arc::new(SyntheticControls {
        commands: Mutex::new(Vec::new()),
    });
    let running = start_probe(&state_root, "ui-probe", controls).await?;
    Ok(DemoServer {
        _root: root,
        state_root,
        running: Some(running),
    })
}

async fn http_request(address: SocketAddr, request: String) -> Result<String, String> {
    let mut stream = timeout(HTTP_TIMEOUT, TcpStream::connect(address))
        .await
        .map_err(|_| "dashboard connect timed out".to_owned())?
        .map_err(|error| error.to_string())?;
    timeout(HTTP_TIMEOUT, async {
        stream
            .write_all(request.as_bytes())
            .await
            .map_err(|error| error.to_string())?;
        let mut response = Vec::new();
        stream
            .read_to_end(&mut response)
            .await
            .map_err(|error| error.to_string())?;
        String::from_utf8(response).map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "dashboard HTTP request timed out".to_owned())?
}

/// Exercise the loopback browser view, origin rejection, manual fallback and close timing.
///
/// # Errors
/// Reports fixture, HTTP or shutdown failures.
pub async fn browser_probe() -> Result<UiProbeReport, String> {
    let open_started = Instant::now();
    let demo = start_demo().await?;
    let open_ms = open_started.elapsed().as_secs_f64() * 1000.0;
    let address = demo.address();
    let token = demo.token().to_owned();
    let model_url = demo.model_url();
    let interaction_started = Instant::now();
    let page = http_request(
        address,
        format!("GET / HTTP/1.1\r\nHost: {address}\r\nX-Codex-Wf-Token: {token}\r\n\r\n"),
    )
    .await?;
    if !page.starts_with("HTTP/1.1 200") || !page.contains("Codex Workflow") {
        return Err("loopback dashboard did not serve the local page".into());
    }
    let result = http_request(
        address,
        format!("GET /result HTTP/1.1\r\nHost: {address}\r\nX-Codex-Wf-Token: {token}\r\n\r\n"),
    )
    .await?;
    if !result.starts_with("HTTP/1.1 200") || !result.contains("Synthetic result") {
        return Err("loopback dashboard did not serve the synthetic result".into());
    }
    let action = r#"{"command":"pause"}"#;
    let denied = http_request(
        address,
        format!(
            "POST /control HTTP/1.1\r\nHost: {address}\r\nOrigin: http://attacker.invalid\r\nX-Codex-Wf-Token: {token}\r\nContent-Length: {}\r\n\r\n{action}",
            action.len()
        ),
    )
    .await?;
    let interaction_ms = interaction_started.elapsed().as_secs_f64() * 1000.0;
    let origin_rejected = denied.starts_with("HTTP/1.1 403");
    let origin_status = denied
        .split_whitespace()
        .nth(1)
        .unwrap_or("missing")
        .to_owned();
    let negotiation = negotiate_mcp_app(&json!({}));
    let no_renderer_fallback = !negotiation.renderer
        && negotiation.mode == "text-fallback"
        && !negotiation.text_fallback.is_empty();
    let manual_viewer =
        "codex-wf ui ui-probe --port 0 (the session token is printed only to the local terminal and stays out of model messages)".to_owned();
    let token_leaked = model_url.contains(&token) || manual_viewer.contains(&token);
    let close_started = Instant::now();
    let shutdown = demo.shutdown().await;
    let close_ms = close_started.elapsed().as_secs_f64() * 1000.0;
    let closed = shutdown.is_ok()
        && timeout(HTTP_TIMEOUT, TcpStream::connect(address))
            .await
            .is_ok_and(|result| result.is_err());
    Ok(UiProbeReport {
        mode: "browser".into(),
        model_url,
        manual_viewer,
        synthetic_data: true,
        origin_rejected,
        origin_status,
        no_renderer_fallback,
        timings: UiTimings {
            open_ms,
            interaction_ms,
            close_ms,
        },
        viewer_closed: closed,
        token_leaked,
    })
}
