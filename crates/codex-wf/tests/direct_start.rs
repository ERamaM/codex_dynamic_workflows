#![allow(clippy::unwrap_used, clippy::expect_used)] // Native no-model startup fixtures and assertions only.
#[path = "support/mcp_client.rs"]
mod mcp_client;
use serde_json::{Value, json};
use std::{
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const SCRIPT: &str =
    "export const meta={name:'direct-start',description:'No agents'};return {answer:4};";

fn command(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_codex-wf"));
    command
        .env("CODEX_HOME", root.join("codex-home"))
        .env("CODEX_WF_HOME", root.join("state"))
        // The backend is never called: the real QuickJS script has zero agents.
        .env("CODEX_WF_CODEX", env!("CARGO_BIN_EXE_codex-wf"))
        .env_remove("WT_SESSION")
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        // No terminal helpers are present in this private fixture environment.
        .env("SystemRoot", root.join("no-terminal-helpers"))
        .stdin(Stdio::null());
    command
}

fn completed(root: &Path, id: &str) -> Value {
    let dir = codex_wf::commands::select_run(&root.join("state"), Some(id)).unwrap();
    let started = Instant::now();
    loop {
        let status = codex_wf::runner::status(&dir).unwrap();
        if status.status == "completed" {
            let output: Value = codex_wf::runner::read_json(&dir.result_path()).unwrap();
            assert_eq!(output["result"], json!({"answer":4}));
            let envelope = codex_wf::mcp::result_envelope(&dir).unwrap();
            assert_eq!(envelope["agents"]["completed"], 0);
            assert_eq!(envelope["budget"]["total"], Value::Null);
            return envelope;
        }
        assert!(
            !matches!(status.status.as_str(), "failed" | "interrupted" | "stopped"),
            "{status:?}; runner log: {}; events: {}",
            std::fs::read_to_string(dir.path().join("runner.log")).unwrap_or_default(),
            std::fs::read_to_string(dir.events_path()).unwrap_or_default()
        );
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "native runner did not complete: {status:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn cli_starts_without_confirmation_or_stdin() {
    let root = tempfile::tempdir().unwrap();
    let script = root.path().join("workflow.js");
    std::fs::write(&script, SCRIPT).unwrap();
    let output = command(root.path())
        .arg("run")
        .arg(&script)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let id = String::from_utf8(output.stdout).unwrap();
    assert!(!String::from_utf8_lossy(&output.stderr).contains("Start this workflow?"));
    completed(root.path(), id.trim());
}

#[test]
fn workflow_run_starts_directly_in_one_call_and_returns_preview() {
    let root = tempfile::tempdir().unwrap();
    let mut command = command(root.path());
    command.arg("mcp").stderr(Stdio::null());
    let mut client = mcp_client::McpClient::from_command(command, &json!({}));
    let response = client.call(
        "workflow_run",
        &json!({"script":SCRIPT,"cwd":root.path(),"args":{}}),
        None,
    );
    assert_ne!(response["isError"], true, "{response}");
    let content = &response["structuredContent"];
    assert!(
        content["preview"]
            .as_str()
            .unwrap()
            .contains("direct-start")
    );
    let id = content["runId"].as_str().unwrap();
    let envelope = completed(root.path(), id);
    assert_eq!(envelope["status"], "completed");
}

#[test]
fn workflow_run_with_wait_seconds_returns_completed_result_inline() {
    let root = tempfile::tempdir().unwrap();
    let mut command = command(root.path());
    command.arg("mcp").stderr(Stdio::null());
    let mut client = mcp_client::McpClient::from_command(command, &json!({}));
    let response = client.call(
        "workflow_run",
        &json!({"script":SCRIPT,"cwd":root.path(),"wait_seconds":6}),
        None,
    );
    assert_ne!(response["isError"], true, "{response}");
    let inline = &response["structuredContent"]["result"];
    assert_eq!(inline["status"], "completed", "{response}");
    assert_eq!(inline["result"], json!({"answer":4}));
}

#[test]
fn mcp_hosted_session_exposes_watch_tools() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("codex-home");
    let state = root.path().join("state");
    std::fs::create_dir(&home).unwrap();
    let host = wf_watch::SessionHost::claim(
        &state,
        "session-fixture",
        &home,
        &root.path().join("fixture-socket"),
    )
    .unwrap();
    let run_client = |host_id: &str, override_watch: bool| {
        let mut command = command(root.path());
        command
            .arg("mcp")
            .env("CODEX_WF_SESSION_HOST", host_id)
            .stderr(Stdio::null());
        if override_watch {
            command.arg("--enable-watch-tools");
        }
        let mut client = mcp_client::McpClient::from_command(command, &json!({}));
        client.list_tools()
    };
    let hosted = run_client("session-fixture", false);
    let tools = hosted["tools"].as_array().unwrap();
    let direct_count = codex_wf::mcp::McpServer::declared_tool_names(false).len();
    assert_eq!(tools.len(), direct_count + 7);
    for name in [
        "workflow_capabilities",
        "monitor_prepare",
        "monitor_start",
        "loop_prepare",
        "loop_start",
        "schedule_wakeup",
        "watch_list",
        "watch_stop",
    ] {
        assert!(tools.iter().any(|tool| tool["name"] == name));
    }
    drop(host);
    assert_eq!(
        run_client("session-fixture", false)["tools"]
            .as_array()
            .unwrap()
            .len(),
        direct_count
    );
    assert_eq!(
        run_client("", true)["tools"].as_array().unwrap().len(),
        tools.len()
    );
}
