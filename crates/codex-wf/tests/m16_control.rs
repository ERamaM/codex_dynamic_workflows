#![allow(clippy::unwrap_used, clippy::too_many_lines)] // Offline M16 CLI/MCP fixtures only.
use clap::Parser as _;
use codex_wf::cli::{Cli, Command};
use codex_wf::mcp::McpServer;
use rmcp::ServiceExt;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

async fn write(writer: &mut (impl tokio::io::AsyncWrite + Unpin), value: Value) {
    let mut bytes = serde_json::to_vec(&value).unwrap();
    bytes.push(b'\n');
    writer.write_all(&bytes).await.unwrap();
    writer.flush().await.unwrap();
}

async fn read(reader: &mut (impl tokio::io::AsyncBufRead + Unpin)) -> Value {
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    serde_json::from_str(&line).unwrap()
}

type TestReader = BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>;
type TestWriter = tokio::io::WriteHalf<tokio::io::DuplexStream>;

async fn connect(root: &std::path::Path) -> (TestReader, TestWriter, tokio::task::JoinHandle<()>) {
    let server = McpServer::with_launcher(root.into(), |_| Ok(42));
    let (server_io, client_io) = tokio::io::duplex(256 * 1024);
    let task = tokio::spawn(async move {
        server
            .serve(server_io)
            .await
            .unwrap()
            .waiting()
            .await
            .unwrap();
    });
    let (reader, mut writer) = tokio::io::split(client_io);
    let mut reader = BufReader::new(reader);
    write(
        &mut writer,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"m16","version":"0"}}}),
    )
    .await;
    assert!(read(&mut reader).await.get("error").is_none());
    write(
        &mut writer,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    )
    .await;
    (reader, writer, task)
}

async fn call_tool(
    reader: &mut TestReader,
    writer: &mut TestWriter,
    id: u64,
    name: &str,
    arguments: Value,
    thread: Option<&str>,
) -> Value {
    let mut params = json!({"name":name,"arguments":arguments});
    if let Some(thread) = thread {
        params["_meta"] = json!({"threadId":thread});
    }
    write(
        writer,
        json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":params}),
    )
    .await;
    read(reader).await
}

fn denial_message(reply: &Value) -> Option<String> {
    if let Some(message) = reply["result"]["structuredContent"]["error"].as_str() {
        return Some(message.to_owned());
    }
    if let Some(message) = reply["error"]["message"].as_str() {
        return Some(message.to_owned());
    }
    if reply["result"]["isError"].as_bool() == Some(true) {
        return Some(reply["result"].to_string());
    }
    None
}

async fn expect_denied(
    reader: &mut TestReader,
    writer: &mut TestWriter,
    id: u64,
    arguments: Value,
    expected: &str,
) {
    let reply = call_tool(
        reader,
        writer,
        id,
        "workflow_control",
        arguments,
        Some("owner"),
    )
    .await;
    let message = denial_message(&reply).unwrap();
    assert!(
        message.contains(expected),
        "expected {expected:?} in {message}"
    );
}

async fn start_owned_run(
    reader: &mut TestReader,
    writer: &mut TestWriter,
    id: u64,
    root: &std::path::Path,
) -> String {
    let reply = call_tool(
        reader,
        writer,
        id,
        "workflow_run",
        json!({"script":"export const meta={name:'m16',description:'fixture'};return 1;","cwd":root}),
        Some("owner"),
    )
    .await;
    assert_ne!(reply["result"]["isError"], true, "{reply}");
    reply["result"]["structuredContent"]["runId"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn workflow_control_schema_lists_agent_actions_without_chat_approvals() {
    let root = tempfile::tempdir().unwrap();
    let (mut reader, mut writer, task) = connect(root.path()).await;
    write(
        &mut writer,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
    )
    .await;
    let tools = read(&mut reader).await;
    let control = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "workflow_control")
        .unwrap();
    let properties = control["inputSchema"]["properties"].as_object().unwrap();
    let schema = control["inputSchema"].to_string();
    for expected in [
        "runId",
        "action",
        "agent_id",
        "generation",
        "message",
        "model_override",
        "effort_override",
    ] {
        assert!(
            properties.contains_key(expected) || schema.contains(expected),
            "missing workflow_control field {expected}: {control}"
        );
    }
    for action in [
        "pause",
        "continue",
        "stop",
        "inspect_agent",
        "stop_agent",
        "restart_agent",
        "steer_agent",
    ] {
        assert!(
            schema.contains(action),
            "missing action {action}: {control}"
        );
    }
    for forbidden in ["approve", "approval", "decision", "request_id"] {
        assert!(
            !properties.contains_key(forbidden),
            "workflow_control must not expose {forbidden}"
        );
    }
    drop(writer);
    drop(reader);
    task.await.unwrap();
}

#[tokio::test]
async fn workflow_control_denies_foreign_callers_for_all_agent_actions() {
    let root = tempfile::tempdir().unwrap();
    let (mut reader, mut writer, task) = connect(root.path()).await;
    let owned = start_owned_run(&mut reader, &mut writer, 2, root.path()).await;
    let run_id = owned.as_str();
    for (id, action) in [
        (3, "inspect_agent"),
        (4, "stop_agent"),
        (5, "restart_agent"),
    ] {
        let reply = call_tool(
            &mut reader,
            &mut writer,
            id,
            "workflow_control",
            json!({"runId":run_id,"action":action,"agent_id":"agent-1","generation":1}),
            Some("other"),
        )
        .await;
        let message = denial_message(&reply).expect("foreign caller must be denied");
        assert!(message.contains("not owned"), "{action}: {message}");
    }
    let steer = call_tool(
        &mut reader,
        &mut writer,
        6,
        "workflow_control",
        json!({"runId":run_id,"action":"steer_agent","agent_id":"agent-1","generation":1,"message":"focus"}),
        Some("other"),
    )
    .await;
    let message = denial_message(&steer).expect("foreign caller must be denied");
    assert!(message.contains("not owned"), "{message}");
    drop(writer);
    drop(reader);
    task.await.unwrap();
}

#[tokio::test]
async fn workflow_control_rejects_invalid_agent_fields() {
    let root = tempfile::tempdir().unwrap();
    let (mut reader, mut writer, task) = connect(root.path()).await;
    let owned = start_owned_run(&mut reader, &mut writer, 2, root.path()).await;
    let run_id = owned.as_str();
    expect_denied(
        &mut reader,
        &mut writer,
        10,
        json!({"runId":run_id,"action":"pause","agent_id":"agent-1"}),
        "does not accept agent_id",
    )
    .await;
    expect_denied(
        &mut reader,
        &mut writer,
        11,
        json!({"runId":run_id,"action":"inspect_agent","agent_id":"agent-1"}),
        "generation",
    )
    .await;
    expect_denied(
        &mut reader,
        &mut writer,
        12,
        json!({"runId":run_id,"action":"stop_agent","agent_id":"agent-1","generation":0}),
        "generation",
    )
    .await;
    expect_denied(
        &mut reader,
        &mut writer,
        13,
        json!({"runId":run_id,"action":"stop_agent","agent_id":"agent-1","generation":1,"message":"hi"}),
        "does not accept message",
    )
    .await;
    expect_denied(
        &mut reader,
        &mut writer,
        14,
        json!({"runId":run_id,"action":"restart_agent","agent_id":"agent-1","generation":1,"message":"hi"}),
        "does not accept message",
    )
    .await;
    expect_denied(
        &mut reader,
        &mut writer,
        15,
        json!({"runId":run_id,"action":"restart_agent","agent_id":"agent-1","generation":1,"model_override":" "}),
        "model",
    )
    .await;
    expect_denied(
        &mut reader,
        &mut writer,
        16,
        json!({"runId":run_id,"action":"restart_agent","agent_id":"agent-1","generation":1,"effort_override":"extreme"}),
        "invalid reasoning effort",
    )
    .await;
    expect_denied(
        &mut reader,
        &mut writer,
        17,
        json!({"runId":run_id,"action":"steer_agent","agent_id":"agent-1","generation":1}),
        "requires message",
    )
    .await;
    drop(writer);
    drop(reader);
    task.await.unwrap();
}

#[tokio::test]
async fn workflow_control_rejects_invalid_steering_and_chat_approvals() {
    let root = tempfile::tempdir().unwrap();
    let (mut reader, mut writer, task) = connect(root.path()).await;
    let owned = start_owned_run(&mut reader, &mut writer, 2, root.path()).await;
    let run_id = owned.as_str();
    let oversized = "x".repeat(8193);
    expect_denied(
        &mut reader,
        &mut writer,
        18,
        json!({"runId":run_id,"action":"steer_agent","agent_id":"agent-1","generation":1,"message":""}),
        "message",
    )
    .await;
    expect_denied(
        &mut reader,
        &mut writer,
        19,
        json!({"runId":run_id,"action":"steer_agent","agent_id":"agent-1","generation":1,"message":oversized}),
        "message",
    )
    .await;
    expect_denied(
        &mut reader,
        &mut writer,
        20,
        json!({"runId":run_id,"action":"steer_agent","agent_id":"agent-1","generation":1,"message":"focus","model_override":"m"}),
        "does not accept model_override",
    )
    .await;
    expect_denied(
        &mut reader,
        &mut writer,
        21,
        json!({"runId":run_id,"action":"approve","agent_id":"agent-1","generation":1}),
        "",
    )
    .await;
    expect_denied(
        &mut reader,
        &mut writer,
        22,
        json!({"runId":run_id,"action":"respond_approval","request_id":"r1","decision":{"type":"approve_once"}}),
        "",
    )
    .await;
    expect_denied(
        &mut reader,
        &mut writer,
        23,
        json!({"runId":run_id,"action":"pause","decision":"approve_once"}),
        "",
    )
    .await;
    drop(writer);
    drop(reader);
    task.await.unwrap();
}

#[test]
fn cli_agent_control_commands_use_stable_identity_and_generation() {
    let inspect =
        Cli::try_parse_from(["codex-wf", "inspect-agent", "run-1", "agent-1", "1"]).unwrap();
    match inspect.command {
        Command::InspectAgent {
            run_id,
            agent_id,
            generation,
        } => {
            assert_eq!(run_id, "run-1");
            assert_eq!(agent_id, "agent-1");
            assert_eq!(generation, 1);
        }
        other => panic!("unexpected command {other:?}"),
    }
    let stop = Cli::try_parse_from(["codex-wf", "stop-agent", "run-1", "agent-1", "2"]).unwrap();
    match stop.command {
        Command::StopAgent {
            run_id,
            agent_id,
            generation,
        } => {
            assert_eq!(run_id, "run-1");
            assert_eq!(agent_id, "agent-1");
            assert_eq!(generation, 2);
        }
        other => panic!("unexpected command {other:?}"),
    }
    let restart = Cli::try_parse_from([
        "codex-wf",
        "restart-agent",
        "run-1",
        "agent-1",
        "2",
        "--model-override",
        "fixture-model",
        "--effort-override",
        "high",
    ])
    .unwrap();
    match restart.command {
        Command::RestartAgent {
            run_id,
            agent_id,
            generation,
            model_override,
            effort_override,
        } => {
            assert_eq!(run_id, "run-1");
            assert_eq!(agent_id, "agent-1");
            assert_eq!(generation, 2);
            assert_eq!(model_override.as_deref(), Some("fixture-model"));
            assert_eq!(effort_override.as_deref(), Some("high"));
        }
        other => panic!("unexpected command {other:?}"),
    }
    let steer =
        Cli::try_parse_from(["codex-wf", "steer-agent", "run-1", "agent-1", "3", "focus"]).unwrap();
    match steer.command {
        Command::SteerAgent {
            run_id,
            agent_id,
            generation,
            message,
        } => {
            assert_eq!(run_id, "run-1");
            assert_eq!(agent_id, "agent-1");
            assert_eq!(generation, 3);
            assert_eq!(message, "focus");
        }
        other => panic!("unexpected command {other:?}"),
    }
    assert!(Cli::try_parse_from(["codex-wf", "inspect-agent", "run-1", "agent-1", "0"]).is_err());
    assert!(Cli::try_parse_from(["codex-wf", "stop-agent", "run-1", "agent-1"]).is_err());
    assert!(Cli::try_parse_from(["codex-wf", "steer-agent", "run-1", "agent-1", "1"]).is_err());
}
