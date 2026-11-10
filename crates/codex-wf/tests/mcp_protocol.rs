#![allow(clippy::unwrap_used)] // Protocol fixtures and assertions only.
use rmcp::ServiceExt;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

async fn write(writer: &mut (impl tokio::io::AsyncWrite + Unpin), value: Value) {
    let mut bytes = serde_json::to_vec(&value).unwrap();
    bytes.push(b'\n');
    writer.write_all(&bytes).await.unwrap();
    writer.flush().await.unwrap();
}
async fn read(reader: &mut (impl tokio::io::AsyncBufRead + Unpin)) -> Value {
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

#[tokio::test]
async fn direct_mcp_threads_cannot_read_or_list_each_others_runs() {
    let root = tempfile::tempdir().unwrap();
    let server = codex_wf::mcp::McpServer::new(root.path().into());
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
    let mut reader = BufReader::new(reader);
    write(&mut writer,json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"0"}}})).await;
    assert!(read(&mut reader).await.get("error").is_none());
    write(
        &mut writer,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    )
    .await;
    write(&mut writer,json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"_meta":{"threadId":"owner"},"name":"workflow_prepare","arguments":{"script":"export const meta={name:'private',description:'test'};return 1;","cwd":root.path()}}})).await;
    let prepared = read(&mut reader).await;
    let run_id = prepared["result"]["structuredContent"]["runId"]
        .as_str()
        .unwrap();
    write(&mut writer,json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"_meta":{"threadId":"other"},"name":"workflow_result","arguments":{"runId":run_id}}})).await;
    assert_eq!(read(&mut reader).await["result"]["isError"], true);
    write(&mut writer,json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"_meta":{"threadId":"other"},"name":"workflow_list"}})).await;
    assert_eq!(
        read(&mut reader).await["result"]["structuredContent"]["runs"],
        json!([])
    );
    write(&mut writer,json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"_meta":{"threadId":"owner"},"name":"workflow_status","arguments":{"runId":run_id}}})).await;
    assert_eq!(
        read(&mut reader).await["result"]["structuredContent"]["status"],
        "prepared"
    );
    drop(writer);
    drop(reader);
    task.await.unwrap();
}

#[tokio::test]
async fn protocol_lists_schemas_prepares_and_rejects_a_modified_start_preview() {
    let root = tempfile::tempdir().unwrap();
    let server = codex_wf::mcp::McpServer::new(root.path().into());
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
    let mut reader = BufReader::new(reader);
    write(&mut writer,json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"0"}}})).await;
    let initialized = read(&mut reader).await;
    assert!(initialized.get("error").is_none(), "{initialized}");
    assert!(
        initialized["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("workflow_wait")
    );
    write(
        &mut writer,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    )
    .await;
    write(
        &mut writer,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
    )
    .await;
    let tools = read(&mut reader).await;
    let names: Vec<_> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"workflow_start") && names.contains(&"workflow_continue"));
    assert!(names.contains(&"workflow_wait"));
    let start = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == "workflow_start")
        .unwrap();
    assert!(start["inputSchema"]["properties"]["preview"].is_object());
    write(&mut writer,json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"workflow_prepare","arguments":{"script":"export const meta={name:'protocol',description:'no agents'}; return 1;","cwd":root.path()}}})).await;
    let prepared = read(&mut reader).await;
    assert_ne!(prepared["result"]["isError"], true, "{prepared}");
    let prepared = &prepared["result"]["structuredContent"];
    write(&mut writer,json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"workflow_start","arguments":{"token":prepared["token"],"preview":"modified preview"}}})).await;
    let refused = read(&mut reader).await;
    assert_eq!(refused["id"], 4);
    assert_eq!(refused["result"]["isError"], true);
    let dir = codex_wf::commands::select_run(root.path(), prepared["runId"].as_str()).unwrap();
    assert_eq!(codex_wf::runner::status(&dir).unwrap().status, "prepared");
    assert!(!dir.events_path().exists());
    check_wait_contract(&mut writer, &mut reader, prepared).await;
    write(&mut writer,json!({"jsonrpc":"2.0","id":30,"method":"tools/call","params":{"name":"workflow_save","arguments":{"runId":prepared["runId"],"scope":"personal"}}})).await;
    assert_eq!(read(&mut reader).await["result"]["isError"], true);
    assert!(!root.path().join("workflows/protocol.js").exists());
    codex_wf::runner::execute(
        dir,
        std::sync::Arc::new(wf_core::fake::FakeBackend::new(vec![])),
    )
    .await
    .unwrap();
    check_saved_workflow(&mut writer, &mut reader, prepared, root.path()).await;
    write(&mut writer,json!({"jsonrpc":"2.0","id":31,"method":"tools/call","params":{"name":"workflow_prepare","arguments":{"script":"export const meta={name:'continue',description:'live fake'}; return await agent('wait');","cwd":root.path()}}})).await;
    let live_run = read(&mut reader).await;
    let id = live_run["result"]["structuredContent"]["runId"]
        .as_str()
        .unwrap();
    tokio::task::LocalSet::new().run_until(async {
        let dir=codex_wf::commands::select_run(root.path(),Some(id)).unwrap();
        let runner_dir=dir.clone();
        let backend=std::sync::Arc::new(wf_core::fake::FakeBackend::new(vec![wf_core::fake::FakePlan {delay:std::time::Duration::from_secs(60),events:vec![],outcome:wf_core::AgentOutcome::Stopped}]));
        let task=tokio::task::spawn_local(async move {codex_wf::runner::execute(runner_dir,backend).await});
        tokio::time::timeout(std::time::Duration::from_secs(3),async {
            while codex_wf::runner::status(&dir).unwrap().status!="running" {tokio::time::sleep(std::time::Duration::from_millis(5)).await;}
        }).await.unwrap();
        codex_wf::control::send(&dir,&wf_core::ControlCommand::Pause).await.unwrap();
        write(&mut writer,json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"workflow_continue","arguments":{"runId":id}}})).await;
        let continued=read(&mut reader).await;
        assert_eq!(continued["id"],5,"continue must return directly, without elicitation");
        assert_ne!(continued["result"]["isError"],true,"{continued}");
        assert_eq!(codex_wf::runner::status(&dir).unwrap().status,"running");
        codex_wf::control::send(&dir,&wf_core::ControlCommand::Stop).await.unwrap();
        task.await.unwrap().unwrap();
    }).await;
    drop(writer);
    drop(reader);
    tokio::time::timeout(std::time::Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
}
async fn check_saved_workflow(
    writer: &mut (impl tokio::io::AsyncWrite + Unpin),
    reader: &mut (impl tokio::io::AsyncBufRead + Unpin),
    prepared: &Value,
    root: &std::path::Path,
) {
    write(writer,json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"workflow_save","arguments":{"runId":prepared["runId"],"scope":"personal"}}})).await;
    let saved = read(reader).await;
    assert_ne!(saved["result"]["isError"], true, "{saved}");
    assert!(root.join("workflows/protocol.js").is_file());
    write(writer,json!({"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"workflow_save","arguments":{"runId":prepared["runId"],"scope":"personal"}}})).await;
    assert_eq!(read(reader).await["result"]["isError"], true);
    write(writer,json!({"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"workflow_prepare","arguments":{"name":"protocol","cwd":root,"args":{"answer":42}}}})).await;
    let response = read(reader).await;
    assert_ne!(response["result"]["isError"], true, "{response}");
    assert!(response["result"]["structuredContent"]["token"].is_string());
}

async fn check_wait_contract(
    writer: &mut (impl tokio::io::AsyncWrite + Unpin),
    reader: &mut (impl tokio::io::AsyncBufRead + Unpin),
    prepared: &Value,
) {
    write(writer,json!({"jsonrpc":"2.0","id":20,"method":"tools/call","params":{"name":"workflow_wait","arguments":{"runId":prepared["runId"],"timeout_seconds":0}}})).await;
    let waiting = read(reader).await;
    assert_ne!(waiting["result"]["isError"], true, "{waiting}");
    assert_eq!(
        waiting["result"]["structuredContent"]["wait"]["reason"],
        "not-started"
    );
    write(writer,json!({"jsonrpc":"2.0","id":21,"method":"tools/call","params":{"name":"workflow_wait","arguments":{"runId":prepared["runId"],"timeout_seconds":51}}})).await;
    assert_eq!(read(reader).await["result"]["isError"], true);
}
