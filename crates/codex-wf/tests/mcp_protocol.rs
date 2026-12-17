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
    let server = codex_wf::mcp::McpServer::with_launcher(root.path().into(), |_| Ok(42));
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
    write(&mut writer,json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"_meta":{"threadId":"owner"},"name":"workflow_run","arguments":{"script":"export const meta={name:'private',description:'test'};return 1;","cwd":root.path()}}})).await;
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
async fn protocol_lists_schema_and_only_creates_a_run_when_requested() {
    let root = tempfile::tempdir().unwrap();
    let server = codex_wf::mcp::McpServer::with_launcher(root.path().into(), |_| Ok(42));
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
    assert_workflow_schema(&tools);
    write(&mut writer,json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"workflow_run","arguments":{"script":"export const meta={name:'protocol',description:'no agents'}; return 1;","cwd":root.path(),"dry_run":true}}})).await;
    let dry_run = read(&mut reader).await;
    assert_eq!(
        dry_run["result"]["structuredContent"]["dryRun"], true,
        "{dry_run}"
    );
    assert!(
        dry_run["result"]["structuredContent"]
            .get("token")
            .is_none()
    );
    assert!(!root.path().join("runs").exists());
    write(&mut writer,json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"workflow_run","arguments":{"script":"export const meta={name:'protocol',description:'no agents'}; return 1;","cwd":root.path()}}})).await;
    let started = read(&mut reader).await;
    let prepared = &started["result"]["structuredContent"];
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
    workflow_control_dispatches_pause_continue_and_stop(&mut writer, &mut reader, root.path())
        .await;
    drop(writer);
    drop(reader);
    tokio::time::timeout(std::time::Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
}
async fn workflow_control_dispatches_pause_continue_and_stop(
    writer: &mut (impl tokio::io::AsyncWrite + Unpin),
    reader: &mut (impl tokio::io::AsyncBufRead + Unpin),
    root: &std::path::Path,
) {
    write(writer,json!({"jsonrpc":"2.0","id":31,"method":"tools/call","params":{"name":"workflow_run","arguments":{"script":"export const meta={name:'continue',description:'live fake'}; return await agent('wait');","cwd":root}}})).await;
    let live_run = read(reader).await;
    let id = live_run["result"]["structuredContent"]["runId"]
        .as_str()
        .unwrap();
    tokio::task::LocalSet::new().run_until(async {
        let dir=codex_wf::commands::select_run(root,Some(id)).unwrap();
        let runner_dir=dir.clone();
        let backend=std::sync::Arc::new(wf_core::fake::FakeBackend::new(vec![wf_core::fake::FakePlan {delay:std::time::Duration::from_secs(60),events:vec![],outcome:wf_core::AgentOutcome::Stopped}]));
        let task=tokio::task::spawn_local(async move {codex_wf::runner::execute(runner_dir,backend).await});
        tokio::time::timeout(std::time::Duration::from_secs(3),async {
            while codex_wf::runner::status(&dir).unwrap().status!="running" {tokio::time::sleep(std::time::Duration::from_millis(5)).await;}
        }).await.unwrap();
        for (seq, action, expected) in [(5, "pause", "paused"), (6, "continue", "running"), (7, "stop", "stopped")] {
            write(writer,json!({"jsonrpc":"2.0","id":seq,"method":"tools/call","params":{"name":"workflow_control","arguments":{"runId":id,"action":action}}})).await;
            let reply = read(reader).await;
            assert_eq!(reply["id"], seq);
            assert_ne!(reply["result"]["isError"], true, "{reply}");
            if action != "stop" {
                assert_eq!(codex_wf::runner::status(&dir).unwrap().status, expected);
            }
        }
        assert_eq!(task.await.unwrap().unwrap().status, wf_core::RunStatus::Stopped);
    }).await;
}
fn assert_workflow_schema(tools: &Value) {
    let names: Vec<_> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"workflow_run") && names.contains(&"workflow_control"));
    assert!(names.contains(&"workflow_wait"));
    let start = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == "workflow_run")
        .unwrap();
    assert!(start["inputSchema"]["properties"]["dry_run"].is_object());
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
    write(writer,json!({"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"workflow_run","arguments":{"name":"protocol","cwd":root,"args":{"answer":42},"dry_run":true}}})).await;
    let response = read(reader).await;
    assert_ne!(response["result"]["isError"], true, "{response}");
    assert_eq!(response["result"]["structuredContent"]["dryRun"], true);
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

type TestReader = BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>;
type TestWriter = tokio::io::WriteHalf<tokio::io::DuplexStream>;

async fn connect_test(
    server: codex_wf::mcp::McpServer,
) -> (TestReader, TestWriter, tokio::task::JoinHandle<()>) {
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
    write(&mut writer,json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"0"}}})).await;
    assert!(read(&mut reader).await.get("error").is_none());
    write(
        &mut writer,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    )
    .await;
    (reader, writer, task)
}

#[tokio::test]
async fn direct_owner_with_thread_id_survives_mcp_server_restart() {
    let root = tempfile::tempdir().unwrap();
    let server = || codex_wf::mcp::McpServer::with_launcher(root.path().into(), |_| Ok(42));
    let (mut reader, mut writer, task) = connect_test(server()).await;
    let request = |thread: Option<&str>| {
        let mut params = json!({"name":"workflow_run","arguments":{
            "script":"export const meta={name:'stable',description:'fixture'};return 1;","cwd":root.path()}});
        if let Some(thread) = thread {
            params["_meta"] = json!({"threadId":thread});
        }
        params
    };
    write(&mut writer, json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":request(Some("stable-thread"))})).await;
    let started = read(&mut reader).await;
    let id = started["result"]["structuredContent"]["runId"]
        .as_str()
        .unwrap()
        .to_owned();
    write(
        &mut writer,
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":request(None)}),
    )
    .await;
    let temporary = read(&mut reader).await["result"]["structuredContent"]["runId"]
        .as_str()
        .unwrap()
        .to_owned();
    drop(writer);
    drop(reader);
    task.await.unwrap();

    let (mut reader, mut writer, task) = connect_test(server()).await;
    write(&mut writer,json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"workflow_status","_meta":{"threadId":"stable-thread"},"arguments":{"runId":id}}})).await;
    assert_eq!(
        read(&mut reader).await["result"]["structuredContent"]["status"],
        "prepared"
    );
    write(&mut writer,json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"workflow_status","arguments":{"runId":temporary}}})).await;
    assert_eq!(read(&mut reader).await["result"]["isError"], true);
    drop(writer);
    drop(reader);
    task.await.unwrap();
}

#[tokio::test]
async fn concurrent_mcp_calls_do_not_stall_on_git_or_disk_io() {
    let root = tempfile::tempdir().unwrap();
    let server = codex_wf::mcp::McpServer::with_launcher(root.path().into(), |run| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(4);
        let release = run.path().join("release");
        std::fs::write(run.path().join("launching"), []).map_err(|e| e.to_string())?;
        while !release.is_file() {
            if std::time::Instant::now() >= until {
                return Err("test launch gate timed out".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        Ok(42)
    });
    let (mut reader, mut writer, task) = connect_test(server).await;
    write(&mut writer,json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"workflow_run","arguments":{"script":"export const meta={name:'concurrency',description:'fixture'};return 1;","cwd":root.path()}}})).await;
    let dir = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            if let Some(dir) = codex_wf::commands::list_runs(root.path())
                .unwrap()
                .into_iter()
                .find(|dir| dir.path().join("launching").is_file())
            {
                break dir;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    write(
        &mut writer,
        json!({"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"workflow_list"}}),
    )
    .await;
    assert_eq!(read(&mut reader).await["id"], 11);
    std::fs::write(dir.path().join("release"), []).unwrap();
    assert_eq!(read(&mut reader).await["id"], 10);
    drop(writer);
    drop(reader);
    task.await.unwrap();
}

#[tokio::test]
async fn workflow_wait_emits_mcp_progress_notifications_when_token_present() {
    let root = tempfile::tempdir().unwrap();
    let server = codex_wf::mcp::McpServer::with_launcher(root.path().into(), |_| Ok(42));
    let (mut reader, mut writer, task) = connect_test(server).await;
    write(&mut writer,json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"workflow_run","arguments":{"script":"export const meta={name:'progress',description:'fixture'};return 1;","cwd":root.path()}}})).await;
    let response = read(&mut reader).await;
    let id = response["result"]["structuredContent"]["runId"]
        .as_str()
        .unwrap();
    let dir = codex_wf::commands::select_run(root.path(), Some(id)).unwrap();
    let lease = wf_store::RunLock::acquire(&dir).unwrap();
    let mut state = codex_wf::runner::status(&dir).unwrap();
    state.status = "running".into();
    state.save(&dir).unwrap();
    wf_store::append_event(
        &dir,
        &wf_core::RunEvent::Phase {
            title: "Review".into(),
        },
    )
    .unwrap();

    write(&mut writer,json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"workflow_wait","_meta":{"progressToken":"fixture-progress"},"arguments":{"runId":id,"timeout_seconds":55}}})).await;
    let progress = read(&mut reader).await;
    assert_eq!(progress["method"], "notifications/progress", "{progress}");
    assert_eq!(progress["params"]["progressToken"], "fixture-progress");
    assert!(
        progress["params"]["message"]
            .as_str()
            .unwrap()
            .contains("Review")
    );

    state.status = "stopped".into();
    state.save(&dir).unwrap();
    drop(lease);
    loop {
        let message = read(&mut reader).await;
        if message["id"] == 3 {
            assert_eq!(
                message["result"]["structuredContent"]["wait"]["terminal"],
                true
            );
            break;
        }
        assert_eq!(message["method"], "notifications/progress");
    }

    drop(writer);
    drop(reader);
    task.await.unwrap();
}

#[test]
fn mcp_direct_mode_hides_hosted_only_watch_tools() {
    let root = tempfile::tempdir().unwrap();
    let server = codex_wf::mcp::McpServer::new(root.path().into());
    let mut tools = server.tool_names();
    tools.sort_unstable();
    assert_eq!(
        tools,
        [
            "catalog_search",
            "channel_ack",
            "channel_create",
            "channel_delete",
            "channel_list",
            "channel_pause",
            "channel_pending",
            "channel_resume",
            "channel_show",
            "workflow_capabilities",
            "workflow_checkpoint_preview",
            "workflow_checkpoint_status",
            "workflow_compare_runs",
            "workflow_control",
            "workflow_list",
            "workflow_open",
            "workflow_result",
            "workflow_run",
            "workflow_save",
            "workflow_search",
            "workflow_status",
            "workflow_wait",
        ]
    );
    assert!(tools.iter().all(|name| name != "channel_ingest"));
}

#[tokio::test]
async fn catalog_search_lists_workflows_and_qualified_names_run_without_creating_runs() {
    let state = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    std::fs::create_dir(project.path().join(".git")).unwrap();
    let project_dir = project.path().join(".codex-wf/workflows");
    std::fs::create_dir_all(&project_dir).unwrap();
    std::fs::write(
        project_dir.join("audit.js"),
        "export const meta={name:'audit',description:'Project audit',tags:['security']};return 7;",
    )
    .unwrap();
    let personal_dir = state.path().join("workflows");
    std::fs::create_dir_all(&personal_dir).unwrap();
    std::fs::write(
        personal_dir.join("audit.js"),
        "export const meta={name:'audit',description:'Personal audit'};return 9;",
    )
    .unwrap();
    let server = codex_wf::mcp::McpServer::with_launcher(state.path().into(), |_| Ok(42));
    let (mut reader, mut writer, task) = connect_test(server).await;
    write(
        &mut writer,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"workflow_search","arguments":{"query":"audit","cwd":project.path()}}}),
    )
    .await;
    let search = read(&mut reader).await;
    assert_ne!(search["result"]["isError"], true, "{search}");
    let content = &search["result"]["structuredContent"];
    let qualified: Vec<_> = content["workflows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["qualifiedName"].as_str().unwrap())
        .collect();
    assert!(qualified.contains(&"project:audit"));
    assert!(qualified.contains(&"personal:audit"));
    assert!(
        content["collisions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|collision| collision["name"] == "audit")
    );
    write(
        &mut writer,
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"catalog_search","arguments":{"tag":"security","cwd":project.path()}}}),
    )
    .await;
    let tagged = read(&mut reader).await;
    assert_eq!(
        tagged["result"]["structuredContent"]["workflows"][0]["qualifiedName"],
        "project:audit"
    );
    write(
        &mut writer,
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"workflow_run","arguments":{"name":"personal:audit","cwd":project.path(),"dry_run":true}}}),
    )
    .await;
    let resolved = read(&mut reader).await;
    assert_ne!(resolved["result"]["isError"], true, "{resolved}");
    assert!(
        resolved["result"]["structuredContent"]["preview"]
            .as_str()
            .unwrap()
            .contains("Personal audit")
    );
    assert!(!state.path().join("runs").exists());
    drop(writer);
    drop(reader);
    task.await.unwrap();
}

#[test]
fn mcp_watch_tool_override_is_an_explicit_cli_option() {
    use clap::Parser as _;
    assert!(
        codex_wf::cli::Cli::try_parse_from(["codex-wf", "mcp", "--enable-watch-tools"]).is_ok()
    );
}
