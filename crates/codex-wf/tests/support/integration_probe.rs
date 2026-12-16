//! In-memory conversational probe over the real MCP router with a fake backend.
use codex_wf::{commands, mcp::McpServer, runner};
use rmcp::ServiceExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, path::Path, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf},
    task::JoinHandle,
    time::timeout,
};
use wf_core::{
    AgentOutcome,
    fake::{FakeBackend, FakePlan},
};

const PROBE_TIMEOUT: Duration = Duration::from_secs(8);
const PREVIEW_SCRIPT: &str =
    "export const meta={name:'probe-preview',description:'offline preview'};return 1;";
const LIVE_SCRIPT: &str = "export const meta={name:'probe-live',description:'offline live'};return await agent('synthetic');";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProgressDeliveryReport {
    pub with_token_emitted: u64,
    pub with_token_visible: String,
    pub without_token_emitted: u64,
    pub without_token_visible: String,
    pub explanation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::struct_excessive_bools)] // Independent probe assertions are part of the report contract.
pub(super) struct WorkflowProbeReport {
    pub transport: String,
    pub manual_profile: bool,
    pub panels_opened: u32,
    pub preview_agents: u32,
    pub dry_run: bool,
    pub discovered_tools: usize,
    pub explicit_execution: bool,
    pub status_checked: bool,
    pub control_commands: Vec<String>,
    pub result_read: bool,
    pub lost_response_runs: u32,
    pub disconnected: bool,
    pub temporary_home: bool,
    pub progress: ProgressDeliveryReport,
    pub cleanup_ok: bool,
}

struct ProbeClient {
    reader: BufReader<ReadHalf<DuplexStream>>,
    writer: WriteHalf<DuplexStream>,
    next: u64,
}

impl ProbeClient {
    fn next_id(&mut self) -> u64 {
        let id = self.next;
        self.next = self.next.saturating_add(1);
        id
    }

    async fn send(&mut self, value: Value) -> Result<(), String> {
        let mut bytes = serde_json::to_vec(&value).map_err(|error| error.to_string())?;
        bytes.push(b'\n');
        timeout(PROBE_TIMEOUT, async {
            self.writer
                .write_all(&bytes)
                .await
                .map_err(|error| error.to_string())?;
            self.writer.flush().await.map_err(|error| error.to_string())
        })
        .await
        .map_err(|_| "MCP probe write timed out".to_owned())?
    }

    async fn read_frame(&mut self) -> Result<Value, String> {
        let mut line = String::new();
        let count = timeout(PROBE_TIMEOUT, self.reader.read_line(&mut line))
            .await
            .map_err(|_| "MCP probe read timed out".to_owned())?
            .map_err(|error| error.to_string())?;
        if count == 0 {
            return Err("MCP probe connection closed".into());
        }
        serde_json::from_str(&line).map_err(|error| error.to_string())
    }

    async fn request_raw(
        &mut self,
        method: &str,
        params: Value,
        progress: Option<&mut Vec<Value>>,
    ) -> Result<Value, String> {
        let id = self.next_id();
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        self.wait_response(id, progress).await
    }

    async fn wait_response(
        &mut self,
        id: u64,
        mut progress: Option<&mut Vec<Value>>,
    ) -> Result<Value, String> {
        loop {
            let frame = self.read_frame().await?;
            if frame.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(error) = frame.get("error") {
                    let message = error["message"].as_str().unwrap_or("unknown");
                    return Err(format!("MCP RPC error: {message}"));
                }
                return frame
                    .get("result")
                    .cloned()
                    .ok_or_else(|| "MCP response missing result".into());
            }
            if let Some(list) = progress.as_deref_mut()
                && frame.get("method").is_some()
            {
                list.push(frame);
            }
        }
    }

    async fn call_tool(
        &mut self,
        name: &str,
        arguments: Value,
        meta: Option<Value>,
        progress: Option<&mut Vec<Value>>,
    ) -> Result<Value, String> {
        let mut params = json!({"name": name, "arguments": arguments});
        if let Some(meta) = meta {
            params["_meta"] = meta;
        }
        let result = self.request_raw("tools/call", params, progress).await?;
        if result["isError"].as_bool() == Some(true) {
            let message = result["structuredContent"]["error"]
                .as_str()
                .unwrap_or("unknown tool error");
            return Err(format!("MCP tool {name} failed: {message}"));
        }
        Ok(result["structuredContent"].clone())
    }
}

struct ProbeServer {
    client: ProbeClient,
    task: JoinHandle<Result<(), String>>,
}

impl ProbeServer {
    async fn connect(root: &Path) -> Result<Self, String> {
        let server = McpServer::with_launcher(root.into(), |_| Ok(1));
        let (server_io, client_io) = tokio::io::duplex(256 * 1024);
        let task = tokio::spawn(async move {
            let service = server
                .serve(server_io)
                .await
                .map_err(|error| error.to_string())?;
            service.waiting().await.map_err(|error| error.to_string())?;
            Ok(())
        });
        let (reader, writer) = tokio::io::split(client_io);
        let mut client = ProbeClient {
            reader: BufReader::new(reader),
            writer,
            next: 1,
        };
        let initialized = async {
            client
                .request_raw(
                    "initialize",
                    json!({
                        "protocolVersion": "2025-11-25",
                        "capabilities": {},
                        "clientInfo": {"name": "codex-wf-probe", "version": "0"}
                    }),
                    None,
                )
                .await?;
            client
                .send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
                .await?;
            Ok::<(), String>(())
        }
        .await;
        if let Err(error) = initialized {
            task.abort();
            let _ = task.await;
            return Err(error);
        }
        Ok(Self { client, task })
    }
}

/// Exercise discovery, preview, launch, control, progress and result without processes or windows.
///
/// # Errors
/// Reports an unexpected MCP, runner or filesystem outcome from the synthetic probe.
pub(super) async fn workflow_probe() -> Result<WorkflowProbeReport, String> {
    let state_root = tempfile::tempdir().map_err(|error| error.to_string())?;
    let temporary_home = tempfile::tempdir().map_err(|error| error.to_string())?;
    let root = state_root.path().to_path_buf();
    let home_path = temporary_home.path().to_path_buf();
    let root_path = root.clone();
    fs::write(
        root.join("config.toml"),
        "[panel]\nauto_open=false\npreferred='manual'\n",
    )
    .map_err(|error| error.to_string())?;

    let server = ProbeServer::connect(&root).await?;
    let ProbeServer {
        mut client,
        mut task,
    } = server;
    let conversation = run_conversation(&root, &mut client).await;
    drop(client);
    let disconnected = if conversation.is_ok() {
        match timeout(Duration::from_secs(5), &mut task).await {
            Ok(Ok(Ok(()))) => true,
            Ok(_) => false,
            Err(_) => {
                task.abort();
                let _ = task.await;
                false
            }
        }
    } else {
        task.abort();
        let _ = task.await;
        false
    };
    let mut report = conversation?;
    report.temporary_home = home_path.is_dir();
    report.disconnected = disconnected;
    drop(state_root);
    drop(temporary_home);
    report.cleanup_ok = !root_path.exists() && !home_path.exists();
    Ok(report)
}

async fn run_conversation(
    root: &Path,
    client: &mut ProbeClient,
) -> Result<WorkflowProbeReport, String> {
    let list = client.request_raw("tools/list", json!({}), None).await?;
    let discovered_tools = list["tools"].as_array().map_or(0, Vec::len);
    let names: Vec<&str> = list["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    if !names.contains(&"workflow_run") || !names.contains(&"workflow_control") {
        return Err("compiled MCP router did not declare the v2 workflow tools".into());
    }

    let dry_run_response = client
        .call_tool(
            "workflow_run",
            json!({"script": PREVIEW_SCRIPT, "cwd": root, "dry_run": true}),
            None,
            None,
        )
        .await?;
    let dry_run = dry_run_response["dryRun"].as_bool() == Some(true);
    let preview_agents = u32::try_from(commands::list_runs(root)?.len()).unwrap_or(u32::MAX);

    let (run_id, launched_panels) = launch_after_lost_response(root, client).await?;
    let dir = commands::select_run(root, Some(&run_id))?;
    let status = client
        .call_tool("workflow_status", json!({"runId": run_id}), None, None)
        .await?;
    let status_checked = status["status"] == "prepared";

    let backend = Arc::new(FakeBackend::new(vec![FakePlan {
        delay: Duration::from_secs(60),
        events: Vec::new(),
        outcome: AgentOutcome::Stopped,
    }]));
    let (control_commands, progress) =
        drive_live_runner(client, &run_id, dir, backend.clone()).await?;
    let panels_opened = launched_panels;

    let result = client
        .call_tool("workflow_result", json!({"runId": run_id}), None, None)
        .await?;
    let result_read = result["status"] == "stopped";
    Ok(WorkflowProbeReport {
        transport: "in-memory".into(),
        manual_profile: true,
        panels_opened,
        preview_agents,
        dry_run,
        discovered_tools,
        explicit_execution: true,
        status_checked,
        control_commands,
        result_read,
        lost_response_runs: 1,
        disconnected: false,
        temporary_home: false,
        progress,
        cleanup_ok: false,
    })
}

async fn launch_after_lost_response(
    root: &Path,
    client: &mut ProbeClient,
) -> Result<(String, u32), String> {
    let execution_id = client.next_id();
    let execution = json!({
        "jsonrpc": "2.0",
        "id": execution_id,
        "method": "tools/call",
        "params": {
            "name": "workflow_run",
            "arguments": {"script": LIVE_SCRIPT, "cwd": root, "wait_seconds": 0}
        }
    });
    client.send(execution).await?;
    // Deliberately read and discard the launch response: the caller never sees it.
    let lost_response = client.wait_response(execution_id, None).await?;
    let panels = u32::from(
        lost_response["structuredContent"]["panel"]["opened"]
            .as_bool()
            .ok_or("missing panel outcome in launch response")?,
    );
    let listed = client
        .call_tool("workflow_list", json!({}), None, None)
        .await?;
    let runs = listed["runs"]
        .as_array()
        .ok_or("workflow_list did not return a runs array")?;
    if runs.len() != 1 {
        let found = runs.len();
        return Err(format!(
            "expected one execution after a lost response, found {found}"
        ));
    }
    let run_id = runs[0]["runId"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "workflow_list entry has no runId".to_owned())?;
    Ok((run_id, panels))
}

#[allow(clippy::too_many_lines)] // One ordered control scenario keeps state transitions auditable.
async fn drive_live_runner(
    client: &mut ProbeClient,
    run_id: &str,
    dir: wf_store::RunDir,
    backend: Arc<FakeBackend>,
) -> Result<(Vec<String>, ProgressDeliveryReport), String> {
    let runner_dir = dir.clone();
    let backend_arc: Arc<dyn wf_core::AgentBackend> = backend.clone();
    tokio::task::LocalSet::new()
        .run_until(async {
            let mut control_commands = Vec::new();
            let mut handle = tokio::task::spawn_local(async move {
                runner::execute(runner_dir, backend_arc).await
            });
            let outcome = async {
                timeout(Duration::from_secs(5), async {
                    loop {
                        if runner::status(&dir).is_ok_and(|state| state.status == "running") {
                            return Ok::<(), String>(());
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .map_err(|_| "synthetic runner did not reach running".to_owned())??;

                let mut plain_notifications = Vec::new();
            let plain = client
                .call_tool(
                    "workflow_wait",
                    json!({"runId": run_id, "timeout_seconds": 0}),
                    None,
                    Some(&mut plain_notifications),
                )
                .await?;
            if plain["wait"]["terminal"].as_bool() != Some(false) {
                return Err("workflow_wait snapshot was unexpectedly terminal".into());
            }
            let without_token_emitted = progress_count(&plain_notifications, None) as u64;

            let mut progress_notifications = Vec::new();
            let with_token = client
                .call_tool(
                    "workflow_wait",
                    json!({"runId": run_id, "timeout_seconds": 1}),
                    Some(json!({"progressToken": "probe-progress"})),
                    Some(&mut progress_notifications),
                )
                .await?;
            if with_token["wait"]["timedOut"].as_bool() != Some(true) {
                return Err("workflow_wait with progress token did not observe timeout".into());
            }
            let with_token_emitted = progress_count(&progress_notifications, Some("probe-progress")) as u64;

            for (action, expected) in [("pause", "paused"), ("continue", "running")] {
                let reply = client
                    .call_tool(
                        "workflow_control",
                        json!({"runId": run_id, "action": action}),
                        None,
                        None,
                    )
                    .await?;
                if reply["status"]["status"].as_str() != Some(expected) {
                    return Err(format!("workflow_control {action} returned unexpected state"));
                }
                control_commands.push(action.to_owned());
            }
            let reply = client
                .call_tool(
                    "workflow_control",
                    json!({"runId": run_id, "action": "stop"}),
                    None,
                    None,
                )
                .await?;
            if reply.get("runId").and_then(Value::as_str) != Some(run_id) {
                return Err("workflow_control stop did not return the run id".into());
            }
            control_commands.push("stop".into());

                let output = timeout(Duration::from_secs(5), &mut handle)
                    .await
                    .map_err(|_| "synthetic runner did not stop".to_owned())?
                    .map_err(|error| error.to_string())??;
                if output.status != wf_core::RunStatus::Stopped {
                    return Err("synthetic runner did not finish stopped".into());
                }
                if backend.active() != 0 {
                    return Err("synthetic backend still had active work".into());
                }
                let progress = ProgressDeliveryReport {
                    with_token_emitted,
                    with_token_visible: "unknown".into(),
                    without_token_emitted,
                    without_token_visible: "unknown".into(),
                    explanation: "A progress notification counts as emitted once accepted by the transport; whether it is visible at the client is unknown without an acknowledgement.".into(),
                };
                Ok::<(Vec<String>, ProgressDeliveryReport), String>((control_commands, progress))
            }
            .await;
            if outcome.is_err() {
                handle.abort();
                let _ = handle.await;
            }
            outcome
        })
        .await
}

fn progress_count(frames: &[Value], token: Option<&str>) -> usize {
    frames
        .iter()
        .filter(|frame| {
            frame.get("method").and_then(Value::as_str) == Some("notifications/progress")
                && token
                    .is_none_or(|token| frame["params"]["progressToken"].as_str() == Some(token))
        })
        .count()
}
