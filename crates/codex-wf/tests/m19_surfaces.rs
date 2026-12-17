#![allow(clippy::unwrap_used)] // Focused CLI, dispatch and MCP protocol fixtures.
use clap::Parser as _;
use codex_wf::{
    cli::{CheckpointCommand, Cli, Command},
    commands::checkpoint::dispatch,
    runner::{RunConfig, RunnerState, write_json},
};
use rmcp::ServiceExt as _;
use serde_json::{Value, json};
use std::path::Path;

async fn write_frame(writer: &mut tokio::io::WriteHalf<tokio::io::DuplexStream>, value: Value) {
    use tokio::io::AsyncWriteExt as _;
    let mut bytes = serde_json::to_vec(&value).unwrap();
    bytes.push(b'\n');
    writer.write_all(&bytes).await.unwrap();
    writer.flush().await.unwrap();
}

async fn read_frame(
    reader: &mut tokio::io::BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>,
) -> Value {
    use tokio::io::AsyncBufReadExt as _;
    let mut line = String::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        reader.read_line(&mut line),
    )
    .await
    .unwrap()
    .unwrap();
    serde_json::from_str(&line).unwrap()
}

fn prepared_run(root: &Path, id: &str, cwd: &Path) {
    let dir = wf_store::RunDir::create(root, id).unwrap();
    let config = RunConfig::new(cwd.to_owned(), json!({"prompt":"fixture"}), None);
    write_json(&dir.path().join("run.json"), &config).unwrap();
    write_json(&dir.path().join("args.json"), &json!({"prompt":"fixture"})).unwrap();
    std::fs::write(
        dir.script_path(),
        "export const meta={name:'m19',description:'fixture'}; return 1;",
    )
    .unwrap();
    RunnerState {
        status: "prepared".into(),
        pid: None,
        paused: false,
        endpoint: None,
        updated_at: None,
    }
    .save(&dir)
    .unwrap();
}

#[test]
fn cli_parses_checkpoint_rewind_fork_and_compare_surfaces() {
    let list = Cli::try_parse_from(["codex-wf", "checkpoint", "list", "run-a"]).unwrap();
    assert!(matches!(
        list.command,
        Command::Checkpoint {
            command: CheckpointCommand::List { .. }
        }
    ));
    assert!(
        Cli::try_parse_from(["codex-wf", "rewind", "run-a", "checkpoint-1", "--preview"]).is_ok()
    );
    assert!(
        Cli::try_parse_from([
            "codex-wf",
            "rewind",
            "run-a",
            "--checkpoint",
            "checkpoint-1",
            "--apply",
            "--preview-hash",
            "abc123"
        ])
        .is_ok()
    );
    assert!(Cli::try_parse_from(["codex-wf", "rewind", "run-a", "--preview"]).is_err());
    assert!(
        Cli::try_parse_from([
            "codex-wf",
            "rewind",
            "run-a",
            "checkpoint-1",
            "--preview",
            "--apply"
        ])
        .is_err()
    );
    assert!(
        Cli::try_parse_from(["codex-wf", "rewind", "run-a", "checkpoint-1", "--apply"]).is_err()
    );
    assert!(
        Cli::try_parse_from([
            "codex-wf",
            "rewind",
            "run-a",
            "checkpoint-1",
            "--preview-hash",
            "abc"
        ])
        .is_err()
    );
    assert!(Cli::try_parse_from(["codex-wf", "fork-run", "run-a"]).is_ok());
    assert!(Cli::try_parse_from(["codex-wf", "compare-runs", "run-a", "run-b"]).is_ok());
}

#[test]
fn dispatch_rejects_invalid_requests_without_touching_state() {
    let root = tempfile::tempdir().unwrap();
    let dir = wf_store::RunDir::create(root.path(), "run-a").unwrap();
    RunnerState {
        status: "prepared".into(),
        pid: None,
        paused: false,
        endpoint: None,
        updated_at: None,
    }
    .save(&dir)
    .unwrap();
    for request in [
        json!({"op":"unknown","runId":"run-a"}),
        json!({"op":"list"}),
        json!({"op":"list","runId":"run-a","extra":true}),
        json!({"op":"list","runId":"run-a","checkpointId":"cp"}),
        json!({"op":"preview","runId":"run-a"}),
        json!({"op":"preview","runId":"run-a","checkpointId":"cp","otherRunId":"run-b"}),
        json!({"op":"restore","runId":"run-a","checkpointId":"cp"}),
        json!({"op":"compare","runId":"run-a"}),
        json!({"op":"fork","runId":"run-a","previewHash":"x"}),
    ] {
        let error = dispatch(root.path(), &request, "owner").unwrap_err();
        assert!(!error.is_empty(), "{request}");
    }
    assert!(dispatch(root.path(), &json!({"op":"list","runId":"run-a"}), " ").is_err());
    assert!(
        dispatch(
            root.path(),
            &json!({"op":"list","runId":"../escape"}),
            "owner"
        )
        .is_err()
    );
    assert!(!dir.path().join("checkpoints").exists());
}

#[test]
fn dispatch_restore_requires_the_run_lock_and_preview_hash() {
    let root = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    prepared_run(root.path(), "run-a", cwd.path());
    let dir = wf_store::RunDir::open(root.path(), "run-a").unwrap();
    let checkpoint =
        wf_store::checkpoint::capture(&dir, "start", 0, json!({"partial":false}), vec![]).unwrap();
    let _lease = wf_store::RunLock::acquire(&dir).unwrap();
    let request = json!({
        "op":"restore",
        "runId":"run-a",
        "checkpointId":checkpoint,
        "previewHash":"deadbeef",
    });
    let error = dispatch(root.path(), &request, "owner").unwrap_err();
    assert!(
        error.to_lowercase().contains("already has a runner")
            || error.to_lowercase().contains("running")
            || error.to_lowercase().contains("lock"),
        "{error}"
    );
}

#[test]
fn dispatch_lists_previews_and_compares_without_exposing_raw_content() {
    let root = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    prepared_run(root.path(), "run-a", cwd.path());
    prepared_run(root.path(), "run-b", cwd.path());
    let dir = wf_store::RunDir::open(root.path(), "run-a").unwrap();
    let checkpoint =
        wf_store::checkpoint::capture(&dir, "phase", 1, json!({"partial":true}), vec![]).unwrap();
    let list = dispatch(root.path(), &json!({"op":"list","runId":"run-a"}), "owner").unwrap();
    assert!(list.to_string().contains(&checkpoint), "{list}");
    let preview = dispatch(
        root.path(),
        &json!({"op":"preview","runId":"run-a","checkpointId":checkpoint}),
        "owner",
    )
    .unwrap();
    assert!(preview["previewHash"].as_str().is_some(), "{preview}");
    let compared = dispatch(
        root.path(),
        &json!({"op":"compare","runId":"run-a","otherRunId":"run-b"}),
        "owner",
    )
    .unwrap();
    for key in [
        "runId",
        "otherRunId",
        "evidence",
        "tasks",
        "models",
        "cost",
        "changes",
    ] {
        assert!(compared.get(key).is_some(), "missing {key}: {compared}");
    }
    assert!(!format!("{compared} {list} {preview}").contains("fixture"));
}

#[tokio::test]
async fn mcp_checkpoint_tools_are_caller_bound_and_read_only() {
    let root = tempfile::tempdir().unwrap();
    let server = codex_wf::mcp::McpServer::with_launcher(root.path().into(), |_| Ok(42));
    let names = server.tool_names();
    assert!(
        names
            .iter()
            .any(|name| name == "workflow_checkpoint_status")
    );
    assert!(
        names
            .iter()
            .any(|name| name == "workflow_checkpoint_preview")
    );
    assert!(names.iter().any(|name| name == "workflow_compare_runs"));
    assert!(!names.iter().any(|name| name.contains("restore")));
    assert!(!names.iter().any(|name| name.contains("rewind")));
    let (server_io, client_io) = tokio::io::duplex(128 * 1024);
    let task = tokio::spawn(async move {
        server
            .serve(server_io)
            .await
            .unwrap()
            .waiting()
            .await
            .unwrap()
    });
    let (reader, mut writer) = tokio::io::split(client_io);
    let mut reader = tokio::io::BufReader::new(reader);
    write_frame(
        &mut writer,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}),
    )
    .await;
    assert!(read_frame(&mut reader).await.get("error").is_none());
    write_frame(
        &mut writer,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    )
    .await;
    write_frame(
        &mut writer,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"_meta":{"threadId":"owner"},"name":"workflow_run","arguments":{"script":"export const meta={name:'m19-mcp',description:'fixture'};return 1;","cwd":root.path()}}}),
    )
    .await;
    let started = read_frame(&mut reader).await;
    let id = started["result"]["structuredContent"]["runId"]
        .as_str()
        .unwrap()
        .to_owned();
    let dir = codex_wf::commands::select_run(root.path(), Some(&id)).unwrap();
    let checkpoint =
        wf_store::checkpoint::capture(&dir, "start", 0, json!({"partial":false}), vec![]).unwrap();
    write_frame(
        &mut writer,
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"_meta":{"threadId":"owner"},"name":"workflow_checkpoint_status","arguments":{"runId":id}}}),
    )
    .await;
    let status = read_frame(&mut reader).await;
    assert_ne!(status["result"]["isError"], true, "{status}");
    assert!(
        status["result"]["structuredContent"]
            .to_string()
            .contains(&checkpoint)
    );
    write_frame(
        &mut writer,
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"_meta":{"threadId":"other"},"name":"workflow_checkpoint_preview","arguments":{"runId":id,"checkpointId":checkpoint}}}),
    )
    .await;
    assert_eq!(read_frame(&mut reader).await["result"]["isError"], true);
    write_frame(
        &mut writer,
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"_meta":{"threadId":"owner"},"name":"workflow_checkpoint_preview","arguments":{"runId":id,"checkpointId":checkpoint}}}),
    )
    .await;
    let preview = read_frame(&mut reader).await;
    assert_ne!(preview["result"]["isError"], true, "{preview}");
    assert!(
        preview["result"]["structuredContent"]["previewHash"]
            .as_str()
            .is_some()
    );
    assert!(
        preview["result"]["structuredContent"]["fallback"]["apply"]
            .as_str()
            .is_some()
    );
    drop(writer);
    drop(reader);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), task).await;
}

#[test]
fn mcp_declared_tools_include_checkpoint_read_only_surfaces() {
    let names = codex_wf::mcp::McpServer::declared_tool_names(false);
    for expected in [
        "workflow_checkpoint_status",
        "workflow_checkpoint_preview",
        "workflow_compare_runs",
    ] {
        assert!(names.iter().any(|name| name == expected), "{expected}");
    }
    assert!(!names.iter().any(|name| name.contains("checkpoint_restore")));
}

#[test]
fn cli_help_mentions_read_only_restore_path() {
    let help = <Cli as clap::CommandFactory>::command()
        .render_long_help()
        .to_string();
    assert!(help.contains("rewind") || help.contains("checkpoint"));
}
