#![allow(clippy::unwrap_used, clippy::too_many_lines)] // Offline M17 host fixtures and assertions only.
use codex_wf::mcp::McpServer;
use rmcp::ServiceExt;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[path = "support/team_fixture.rs"]
mod team_fixture;
use team_fixture::{MemberSpec, MessageSpec, TaskSpec, build_team};

const SECRET_BODY: &str = "private message body that must never be published";

fn append_snapshot(dir: &wf_store::RunDir) {
    let built = build_team(
        &[
            MemberSpec::new("builder", "worker"),
            MemberSpec::new("coordinator", "coordinator"),
        ],
        &[TaskSpec::new("implement", "builder", &["src/lib.rs"]).agent_id("agent-builder")],
        &[MessageSpec::new(
            "coordinator",
            "builder",
            SECRET_BODY,
            "host-secret-1",
        )],
    )
    .unwrap();
    team_fixture::append_snapshot(dir, 1, built.read).unwrap();
}

fn run_fixture(root: &std::path::Path) -> (wf_store::RunDir, String) {
    let repo = root.join("repo");
    std::fs::create_dir(&repo).unwrap();
    let config = codex_wf::runner::RunConfig::new(repo, Value::Null, None);
    let dir = codex_wf::commands::prepare_run(
        &root.join("state"),
        "export const meta={name:'m17',description:'fixture'};return 1;",
        &config,
    )
    .unwrap();
    codex_wf::runner::RunnerState {
        status: "completed".into(),
        pid: None,
        paused: false,
        endpoint: None,
        updated_at: None,
    }
    .save(&dir)
    .unwrap();
    let id = codex_wf::commands::run_id(&dir).unwrap();
    (dir, id)
}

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

#[test]
fn cli_status_includes_read_only_team_board_without_private_messages() {
    let fixture = tempfile::tempdir().unwrap();
    let (dir, id) = run_fixture(fixture.path());
    let status = |root: &std::path::Path| {
        std::process::Command::new(env!("CARGO_BIN_EXE_codex-wf"))
            .args(["status", &id])
            .env("CODEX_WF_HOME", root.join("state"))
            .env("CODEX_HOME", root.join("codex-home"))
            .output()
            .unwrap()
    };
    let before = status(fixture.path());
    assert!(before.status.success());
    let empty: Value = serde_json::from_slice(&before.stdout).unwrap();
    assert!(empty["team"].is_null(), "{empty}");

    append_snapshot(&dir);
    let output = status(fixture.path());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["team"]["tasks"][0]["id"], "implement");
    assert_eq!(value["team"]["tasks"][0]["owner"], "builder");
    assert_eq!(value["team"]["pending"]["builder"], 1);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(!text.contains(SECRET_BODY), "{text}");
}

#[tokio::test]
async fn mcp_workflow_status_includes_team_board_without_private_messages() {
    let fixture = tempfile::tempdir().unwrap();
    let repo = fixture.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let root = fixture.path().join("state");
    let server = McpServer::with_launcher(root.clone(), |_| Ok(42));
    let (server_io, client_io) = tokio::io::duplex(128 * 1024);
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
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"m17","version":"0"}}}),
    )
    .await;
    assert!(read(&mut reader).await.get("error").is_none());
    write(
        &mut writer,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    )
    .await;
    write(
        &mut writer,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"_meta":{"threadId":"owner"},"name":"workflow_run","arguments":{"script":"export const meta={name:'m17-board',description:'fixture'};return 1;","cwd":repo,"wait_seconds":0}}}),
    )
    .await;
    let started = read(&mut reader).await;
    let id = started["result"]["structuredContent"]["runId"]
        .as_str()
        .unwrap()
        .to_owned();
    let dir = codex_wf::commands::select_run(&root, Some(&id)).unwrap();
    append_snapshot(&dir);
    write(
        &mut writer,
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"_meta":{"threadId":"owner"},"name":"workflow_status","arguments":{"runId":id}}}),
    )
    .await;
    let response = read(&mut reader).await;
    assert_ne!(response["result"]["isError"], true, "{response}");
    let content = &response["result"]["structuredContent"];
    assert_eq!(content["team"]["tasks"][0]["id"], "implement");
    assert_eq!(content["team"]["pending"]["builder"], 1);
    let text = response.to_string();
    assert!(!text.contains(SECRET_BODY), "{text}");
    drop(writer);
    drop(reader);
    task.await.unwrap();
}

#[test]
fn cli_team_stage_is_explicit_and_reports_missing_board() {
    let fixture = tempfile::tempdir().unwrap();
    let (dir, id) = run_fixture(fixture.path());
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_codex-wf"))
        .args(["team-stage", &id])
        .env("CODEX_WF_HOME", fixture.path().join("state"))
        .env("CODEX_HOME", fixture.path().join("codex-home"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("team board"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        std::fs::metadata(dir.path().join("run.json"))
            .unwrap()
            .len()
            > 0
    );
}
