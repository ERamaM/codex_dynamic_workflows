#![allow(clippy::unwrap_used, clippy::too_many_lines)] // Offline M15 integration fixtures only.
use codex_wf::mcp::McpServer;
use rmcp::ServiceExt;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use wf_core::config::{PanelSurface, WorkflowConfig};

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

async fn connect(
    root: &std::path::Path,
) -> (
    BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>,
    tokio::io::WriteHalf<tokio::io::DuplexStream>,
    tokio::task::JoinHandle<()>,
) {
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
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"m15","version":"0"}}}),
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
    reader: &mut BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>,
    writer: &mut tokio::io::WriteHalf<tokio::io::DuplexStream>,
    id: u64,
    name: &str,
    arguments: Value,
) -> Value {
    write(
        writer,
        json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
    )
    .await;
    read(reader).await
}

#[test]
fn m15_panel_surface_contract_keeps_v2_config_compatible() {
    let root = tempfile::tempdir().unwrap();
    assert_eq!(WorkflowConfig::default().panel.surface, None);
    for (text, expected) in [
        ("auto", PanelSurface::Auto),
        ("text", PanelSurface::Text),
        ("inline", PanelSurface::Inline),
        ("browser", PanelSurface::Browser),
        ("external", PanelSurface::External),
    ] {
        std::fs::write(
            root.path().join("config.toml"),
            format!("[panel]\nsurface = '{text}'\n"),
        )
        .unwrap();
        let config = wf_store::config::load_global(root.path()).unwrap();
        assert_eq!(config.panel.surface, Some(expected));
    }
    std::fs::write(
        root.path().join("config.toml"),
        "[panel]\nsurface = 'remote'\n",
    )
    .unwrap();
    assert!(wf_store::config::load_global(root.path()).is_err());
    std::fs::write(
        root.path().join("config.toml"),
        "[panel]\nauto_open = false\npreferred = 'manual'\n",
    )
    .unwrap();
    let v2 = wf_store::config::load_global(root.path()).unwrap();
    assert_eq!(v2.panel.surface, None);
    assert!(!v2.panel.auto_open);
}

#[tokio::test]
async fn m15_workflow_capabilities_negotiates_and_rejects_future_contract() {
    let root = tempfile::tempdir().unwrap();
    let (mut reader, mut writer, task) = connect(root.path()).await;
    write(
        &mut writer,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
    )
    .await;
    let tools = read(&mut reader).await;
    assert!(
        tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "workflow_capabilities")
    );
    let response = call_tool(
        &mut reader,
        &mut writer,
        3,
        "workflow_capabilities",
        json!({}),
    )
    .await;
    assert_ne!(response["result"]["isError"], true, "{response}");
    let caps = &response["result"]["structuredContent"];
    assert_eq!(caps["contractVersion"], 1);
    let operations = caps["operations"].as_array().unwrap();
    assert!(operations.iter().any(|value| value == "workflow_run"));
    assert!(operations.iter().any(|value| value == "workflow_status"));
    let surfaces: Vec<_> = caps["surfaces"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for expected in ["text", "inline", "browser", "external"] {
        assert!(surfaces.contains(&expected), "missing surface {expected}");
    }
    assert_eq!(caps["progress"], true);
    assert!(caps["backend"].is_string());
    let rejected = call_tool(
        &mut reader,
        &mut writer,
        4,
        "workflow_capabilities",
        json!({"unknownField": true}),
    )
    .await;
    assert_eq!(rejected["result"]["isError"], true);
    let future = call_tool(
        &mut reader,
        &mut writer,
        5,
        "workflow_capabilities",
        json!({"contractVersion": 2}),
    )
    .await;
    assert_eq!(future["result"]["isError"], true);
    let negotiated = call_tool(
        &mut reader,
        &mut writer,
        6,
        "workflow_capabilities",
        json!({"clientCapabilities":{"extensions":{"io.modelcontextprotocol/ui":{"mimeTypes":["text/html;profile=mcp-app"]}}}}),
    )
    .await;
    assert_eq!(negotiated["result"]["structuredContent"]["renderer"], true);
    drop(writer);
    drop(reader);
    task.await.unwrap();
}

#[tokio::test]
async fn m15_workflow_status_summary_cursor_and_large_result_reference() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("config.toml"),
        "[panel]\nauto_open=false\npreferred='manual'\n",
    )
    .unwrap();
    let (mut reader, mut writer, task) = connect(root.path()).await;
    let started = call_tool(
        &mut reader,
        &mut writer,
        2,
        "workflow_run",
        json!({"script":"export const meta={name:'m15-summary',description:'fixture',phases:[{title:'Review'}]};return 1;","cwd":root.path(),"wait_seconds":0}),
    )
    .await;
    let id = started["result"]["structuredContent"]["runId"]
        .as_str()
        .unwrap()
        .to_owned();
    let dir = codex_wf::commands::select_run(root.path(), Some(&id)).unwrap();
    let status = call_tool(
        &mut reader,
        &mut writer,
        3,
        "workflow_status",
        json!({"runId": id}),
    )
    .await;
    assert_ne!(status["result"]["isError"], true, "{status}");
    let content = &status["result"]["structuredContent"];
    assert_eq!(content["status"], "prepared");
    assert!(content["cursor"].is_string());
    let summary = &content["summary"];
    assert_eq!(summary["completed"], 0);
    assert_eq!(summary["active"], 0);
    assert_eq!(summary["failed"], 0);
    assert_eq!(summary["skipped"], 0);
    assert!(summary["text"].as_str().unwrap().len() <= 4096);
    assert!(!summary.to_string().contains('%'));
    assert!(summary["nextAction"].is_string());
    assert!(summary["knownTokens"].is_u64());
    assert!(summary["usage"]["knownTokens"].is_u64());

    wf_store::append_event(
        &dir,
        &wf_core::RunEvent::Phase {
            title: "Review".into(),
        },
    )
    .unwrap();
    let page = call_tool(
        &mut reader,
        &mut writer,
        4,
        "workflow_status",
        json!({"runId": id, "detail": true, "cursor": content["cursor"]}),
    )
    .await;
    let page = &page["result"]["structuredContent"];
    assert!(page["detail"]["items"].as_array().is_some());
    assert!(page["cursor"].is_string());

    let launched = call_tool(&mut reader,&mut writer, 6, "workflow_run",
        json!({"script":"export const meta={name:'m15-large',description:'fixture'}; return 'x'.repeat(81920);","cwd":root.path(),"wait_seconds":0})).await;
    let large_id = launched["result"]["structuredContent"]["runId"]
        .as_str()
        .unwrap();
    let large_dir = codex_wf::commands::select_run(root.path(), Some(large_id)).unwrap();
    codex_wf::runner::execute(
        large_dir,
        std::sync::Arc::new(wf_core::fake::FakeBackend::new(vec![])),
    )
    .await
    .unwrap();
    let large = call_tool(
        &mut reader,
        &mut writer,
        5,
        "workflow_result",
        json!({"runId": large_id}),
    )
    .await;
    assert!(
        large["result"]["structuredContent"].is_object(),
        "{large:.200}"
    );
    let large = &large["result"]["structuredContent"];
    assert!(large["result"].is_null());
    assert!(large["resultPath"].as_str().is_some());
    assert!(large["summary"]["nextAction"].is_string());

    drop(writer);
    drop(reader);
    task.await.unwrap();
}

#[tokio::test]
async fn m15_wait_progress_final_is_immediate_and_deduplicated() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("config.toml"),
        "[panel]\nauto_open=false\npreferred='manual'\n",
    )
    .unwrap();
    let (mut reader, mut writer, task) = connect(root.path()).await;
    let started = call_tool(
        &mut reader,
        &mut writer,
        2,
        "workflow_run",
        json!({"script":"export const meta={name:'m15-progress',description:'fixture'};return 1;","cwd":root.path(),"wait_seconds":0}),
    )
    .await;
    let id = started["result"]["structuredContent"]["runId"]
        .as_str()
        .unwrap()
        .to_owned();
    let dir = codex_wf::commands::select_run(root.path(), Some(&id)).unwrap();
    codex_wf::runner::execute(
        dir,
        std::sync::Arc::new(wf_core::fake::FakeBackend::new(vec![])),
    )
    .await
    .unwrap();
    let id_run = started["result"]["structuredContent"]["runId"].clone();
    let wait = |request_id: u64| {
        json!({"jsonrpc":"2.0","id":request_id,"method":"tools/call","params":{
            "name":"workflow_wait",
            "_meta":{"progressToken":"m15-final-token"},
            "arguments":{"runId":id_run, "timeout_seconds":1}}})
    };
    write(&mut writer, wait(40)).await;
    let first = read(&mut reader).await;
    assert_eq!(first["method"], "notifications/progress", "{first}");
    let response = read(&mut reader).await;
    assert_eq!(response["id"], 40);
    assert_eq!(
        response["result"]["structuredContent"]["wait"]["terminal"],
        true
    );
    write(&mut writer, wait(41)).await;
    let repeated = read(&mut reader).await;
    assert_eq!(
        repeated["id"], 41,
        "repeated final must not emit progress: {repeated}"
    );
    drop(writer);
    drop(reader);
    task.await.unwrap();
}

#[tokio::test]
async fn m15_integrated_surfaces_fall_back_to_text_without_external_windows() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("config.toml"),
        "[panel]\nsurface = 'auto'\nauto_open = true\n",
    )
    .unwrap();
    let (mut reader, mut writer, task) = connect(root.path()).await;
    let started = call_tool(
        &mut reader,
        &mut writer,
        2,
        "workflow_run",
        json!({"script":"export const meta={name:'m15-surface',description:'fixture'};return 1;","cwd":root.path(),"wait_seconds":0}),
    )
    .await;
    let panel = &started["result"]["structuredContent"]["panel"];
    assert_eq!(panel["opened"], false, "{started}");
    assert_ne!(panel["mode"], "external");
    assert!(panel["fallback"].is_string());
    assert!(
        panel["actions"]
            .as_array()
            .is_some_and(|actions| actions.len() >= 4)
    );

    for (offset, surface) in ["text", "inline", "browser"].into_iter().enumerate() {
        std::fs::write(
            root.path().join("config.toml"),
            format!("[panel]\nsurface = '{surface}'\nauto_open = true\n"),
        )
        .unwrap();
        let started = call_tool(
            &mut reader,
            &mut writer,
            10 + u64::try_from(offset).unwrap(),
            "workflow_run",
            json!({"script":"export const meta={name:'m15-surface',description:'fixture'};return 1;","cwd":root.path(),"wait_seconds":0}),
        )
        .await;
        let panel = &started["result"]["structuredContent"]["panel"];
        assert_eq!(panel["opened"], false, "{surface}: {started}");
        assert_eq!(
            panel["mode"],
            if surface == "browser" {
                "browser"
            } else {
                "text"
            }
        );
        let encoded = panel.to_string();
        assert!(!encoded.contains("token="));
        if surface == "browser" {
            assert!(panel["command"].as_str().unwrap().contains("ui"));
            assert_eq!(panel["manual"], true);
        }
    }
    std::fs::write(
        root.path().join("config.toml"),
        "[panel]\nsurface = 'external'\nauto_open = false\n",
    )
    .unwrap();
    let started = call_tool(
        &mut reader,
        &mut writer,
        30,
        "workflow_run",
        json!({"script":"export const meta={name:'m15-surface',description:'fixture'};return 1;","cwd":root.path(),"wait_seconds":0}),
    )
    .await;
    assert_eq!(
        started["result"]["structuredContent"]["panel"]["opened"],
        false
    );
    drop(writer);
    drop(reader);
    task.await.unwrap();
}
