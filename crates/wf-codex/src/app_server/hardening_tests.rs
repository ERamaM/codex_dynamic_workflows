use super::*;

#[test]
fn workspace_thread_sandbox_accepts_only_local_writable_roots() {
    let cwd = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    for (roots, expected) in [
        (json!([cwd.path()]), true),
        (json!([outside.path()]), false),
        (json!(["."]), false),
        (json!("bad shape"), false),
    ] {
        let sandbox = json!({"type":"workspaceWrite","networkAccess":false,"writableRoots":roots});
        assert_eq!(
            valid_thread_sandbox(&sandbox, SandboxMode::WorkspaceWrite, cwd.path()),
            expected
        );
        assert!(!valid_thread_sandbox(
            &sandbox,
            SandboxMode::ReadOnly,
            cwd.path()
        ));
    }
}

#[tokio::test]
async fn app_server_cancels_waiting_for_thread_or_turn_start() {
    for at_turn in [false, true] {
        let (transport, peer) = tokio::io::duplex(64 * 1024);
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        let fixture = tokio::spawn(async move {
            let mut ws = accept_async(peer).await.unwrap();
            init(&mut ws).await;
            if at_turn {
                start(&mut ws, "a").await;
                recv(&mut ws, "turn/start").await;
            } else {
                recv(&mut ws, "thread/start").await;
            }
            stop.cancel();
            if at_turn {
                let close = recv(&mut ws, "thread/unsubscribe").await;
                reply(&mut ws, &close, json!({})).await;
            }
            assert!(matches!(ws.next().await, Some(Ok(Message::Close(_)))));
        });
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            run_stream(
                transport,
                AgentSpec::new("fixture"),
                mpsc::channel(16).0,
                cancel,
            ),
        )
        .await;
        assert!(
            matches!(result, Ok(Ok(AgentOutcome::Stopped))),
            "{result:?}"
        );
        fixture.await.unwrap();
    }
}

#[tokio::test]
#[ignore = "requires an installed compatible Codex CLI; local app-server handshake only, no turn"]
async fn app_server_real_zero_quota_handshake() {
    const CHILD: &str = "WF_TEST_HANDSHAKE_HOME";
    if let Some(home) = std::env::var_os(CHILD) {
        assert_eq!(std::env::var_os("CODEX_HOME"), Some(home.clone()));
        let root = std::path::PathBuf::from(home);
        let backend = AppServerBackend::launch(
            CodexBackend {
                program: crate::resolve_codex(&crate::Env::current()).unwrap(),
                cwd: root.clone(),
                run_dir: root,
            },
            None,
        )
        .await
        .unwrap();
        let session = backend
            .start_session(AgentSpec::new(""), CancellationToken::new())
            .await
            .unwrap();
        session.close().await.unwrap();
        backend.shutdown().await.unwrap();
    } else {
        let home = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "app_server::tests::hardening::app_server_real_zero_quota_handshake",
            ])
            .env(CHILD, home.path())
            .env("CODEX_HOME", home.path())
            .status()
            .unwrap();
        assert!(status.success());
    }
}

#[tokio::test]
async fn app_server_handles_4mib_frame_without_dropping_parallel_agents() {
    let (transport, peer) = tokio::io::duplex(64 * 1024);
    let fixture = tokio::spawn(async move {
        let mut ws = accept_async(peer).await.unwrap();
        init(&mut ws).await;
        let first = recv(&mut ws, "thread/start").await;
        let second = recv(&mut ws, "thread/start").await;
        for open in [first, second] {
            reply(&mut ws,&open,json!({"thread":{"id":open["params"]["model"]},"sandbox":{"type":"readOnly"},"approvalPolicy":"never"})).await;
        }
        for _ in 0..2 {
            let turn = recv(&mut ws, "turn/start").await;
            reply(&mut ws, &turn, json!({"turn":{"id":"t"}})).await;
        }
        ws.send(Message::Text("unrecognized diagnostic line".into()))
            .await
            .unwrap();
        for (thread, text) in [
            ("large", "x".repeat(4 * 1024 * 1024)),
            ("small", "done".into()),
        ] {
            send(&mut ws,json!({"method":"item/completed","params":{"threadId":thread,"turnId":"t","item":{"type":"agentMessage","text":text}}})).await;
            send(&mut ws,json!({"method":"turn/completed","params":{"threadId":thread,"turn":{"id":"t","status":"completed"}}})).await;
        }
        for _ in 0..2 {
            let close = recv(&mut ws, "thread/unsubscribe").await;
            reply(&mut ws, &close, json!({})).await;
        }
    });
    let client = Client::connect(transport, CancellationToken::new())
        .await
        .unwrap();
    let run = |name: &str| {
        let mut spec = AgentSpec::new("fixture");
        spec.model = Some(name.into());
        run_agent(
            &client,
            Path::new("."),
            spec,
            mpsc::channel(16).0,
            CancellationToken::new(),
        )
    };
    let (large, small) = tokio::join!(run("large"), run("small"));
    assert!(matches!(large,Ok(AgentOutcome::Completed{text,..}) if text.len()==4*1024*1024));
    assert!(matches!(small,Ok(AgentOutcome::Completed{text,..}) if text=="done"));
    fixture.await.unwrap();
    client.shutdown().await;
}

struct WaitForDelta(Arc<tokio::sync::Notify>);
impl ApprovalHandler for WaitForDelta {
    fn review(
        &self,
        _: ApprovalRequest,
        _: CancellationToken,
    ) -> BackendFuture<'_, ApprovalDecision> {
        Box::pin(async move {
            self.0.notified().await;
            ApprovalDecision::ApproveOnce
        })
    }
}

#[tokio::test]
async fn app_server_drains_deltas_during_approval_wait_without_evicting_thread() {
    let (transport, peer) = tokio::io::duplex(64 * 1024);
    let fixture = tokio::spawn(async move {
        let mut ws = accept_async(peer).await.unwrap();
        init(&mut ws).await;
        let open = recv(&mut ws, "thread/start").await;
        reply(
            &mut ws,
            &open,
            json!({"thread":{"id":"a"},"sandbox":{"type":"readOnly"},
            "approvalPolicy":open["params"]["approvalPolicy"],"approvalsReviewer":"user"}),
        )
        .await;
        let turn = recv(&mut ws, "turn/start").await;
        reply(&mut ws, &turn, json!({"turn":{"id":"t"}})).await;
        send(
            &mut ws,
            json!({"id":4321,"method":"item/commandExecution/requestApproval","params":{
                "threadId":"a","turnId":"t","kind":"command","command":"git status","cwd":"."
            }}),
        )
        .await;
        for _ in 0..2400 {
            send(&mut ws,json!({"method":"item/agentMessage/delta","params":{"threadId":"a","turnId":"t","itemId":"m","delta":"x"}})).await;
        }
        let reply_frame = ws.next().await.unwrap().unwrap();
        let decision: Value = serde_json::from_str(reply_frame.to_text().unwrap()).unwrap();
        assert_eq!(decision, json!({"id":4321,"result":{"decision":"accept"}}));
        send(&mut ws,json!({"method":"item/completed","params":{"threadId":"a","turnId":"t","item":{"type":"agentMessage","text":"done"}}})).await;
        send(&mut ws,json!({"method":"turn/completed","params":{"threadId":"a","turn":{"id":"t","status":"completed"}}})).await;
        let close = recv(&mut ws, "thread/unsubscribe").await;
        reply(&mut ws, &close, json!({})).await;
    });
    let drained = Arc::new(tokio::sync::Notify::new());
    let handler = Arc::new(WaitForDelta(drained.clone()));
    let client = Client::connect_with_approvals(transport, CancellationToken::new(), Some(handler))
        .await
        .unwrap();
    let mut spec = AgentSpec::new("fixture");
    spec.agent_id = Some("agent-1".into());
    let (tx, mut rx) = mpsc::channel(32);
    let consuming = tokio::spawn(async move {
        while let Some(event) = rx.recv().await {
            if matches!(event, AgentEvent::ActivityDelta { .. }) {
                drained.notify_one();
            }
        }
    });
    let result = tokio::time::timeout(
        Duration::from_secs(3),
        run_agent(&client, Path::new("."), spec, tx, CancellationToken::new()),
    )
    .await;
    assert!(
        matches!(result,Ok(Ok(AgentOutcome::Completed{ref text,..})) if text=="done"),
        "{result:?}"
    );
    consuming.await.unwrap();
    fixture.await.unwrap();
    client.shutdown().await;
}

#[test]
fn app_server_tool_parser_marks_nonzero_exit_failed_and_keeps_mcp_server_and_search_query() {
    for (item, label, status) in [
        (
            json!({"type":"commandExecution","command":"git status","exitCode":2}),
            "git status",
            wf_core::ToolStatus::Failed,
        ),
        (
            json!({"type":"mcpToolCall","server":"local","tool":"inspect","status":"cancelled"}),
            "local.inspect",
            wf_core::ToolStatus::Failed,
        ),
        (
            json!({"type":"webSearch","query":"rust filesystem documentation"}),
            "web search: rust filesystem documentation",
            wf_core::ToolStatus::Completed,
        ),
    ] {
        assert!(matches!(events::tool("item/completed",&item).unwrap(),
            AgentEvent::ToolCall {name,status:actual,..} if name==label && actual==status));
    }
}

#[tokio::test]
async fn app_server_rejects_additional_permissions_and_unexpected_network_access() {
    let frame = json!({"method":"item/commandExecution/requestApproval","params":{
        "kind":"command","command":"git status","cwd":".","additionalPermissions":{"network":{"enabled":true}}
    }});
    assert!(
        approvals::request(&frame, "agent-1", true)
            .blocked
            .is_some()
    );
    for (sandbox, policy) in [
        (
            json!({"type":"readOnly","networkAccess":true}),
            json!("never"),
        ),
        (
            json!({"type":"readOnly","networkAccess":false}),
            json!("on-request"),
        ),
    ] {
        let opened = json!({"thread":{"id":"a"},"sandbox":sandbox,"approvalPolicy":policy});
        let (transport, peer) = tokio::io::duplex(64 * 1024);
        let fixture = tokio::spawn(async move {
            let mut ws = accept_async(peer).await.unwrap();
            init(&mut ws).await;
            let open = recv(&mut ws, "thread/start").await;
            reply(&mut ws, &open, opened).await;
            let close = recv(&mut ws, "thread/unsubscribe").await;
            send(
                &mut ws,
                json!({"id":close["id"],"error":{"message":"fixture unsubscribe failure"}}),
            )
            .await;
        });
        let client = Client::connect(transport, CancellationToken::new())
            .await
            .unwrap();
        let result = open_thread(&client, Path::new("."), &AgentSpec::new("")).await;
        assert!(
            matches!(result, Err(reason) if reason.contains("sandbox") || reason.contains("approval policy"))
        );
        client.shutdown().await;
        fixture.await.unwrap();
    }
}

#[tokio::test]
async fn app_server_accepts_forward_compatible_granular_approval_policy_fields() {
    let (transport, peer) = tokio::io::duplex(64 * 1024);
    let fixture = tokio::spawn(async move {
        let mut ws = accept_async(peer).await.unwrap();
        init(&mut ws).await;
        let open = recv(&mut ws, "thread/start").await;
        let mut policy = open["params"]["approvalPolicy"].clone();
        policy["granular"]["futureField"] = json!(false);
        reply(
            &mut ws,
            &open,
            json!({"thread":{"id":"a"},"sandbox":{"type":"readOnly","networkAccess":false},
            "approvalPolicy":policy,"approvalsReviewer":"user"}),
        )
        .await;
        let close = recv(&mut ws, "thread/unsubscribe").await;
        reply(&mut ws, &close, json!({})).await;
    });
    let client = Client::connect_with_approvals(
        transport,
        CancellationToken::new(),
        Some(Arc::new(Approve::default())),
    )
    .await
    .unwrap();
    let result = open_thread(&client, Path::new("."), &AgentSpec::new("")).await;
    assert!(result.is_ok());
    unsubscribe(&client, "a").await.unwrap();
    client.shutdown().await;
    fixture.await.unwrap();
}

#[tokio::test]
async fn app_server_preserves_retryable_5xx_overload_and_completed_outcome_on_unsubscribe_error() {
    for (error, kind) in [
        (
            json!({"message":"unavailable","status_code":"503"}),
            FailureKind::Generic,
        ),
        (
            json!({"message":"unavailable","codexErrorInfo":"serverOverloaded"}),
            FailureKind::Generic,
        ),
        (
            json!({"message":"unavailable","codexErrorInfo":{"httpConnectionFailed":{"httpStatusCode":502}}}),
            FailureKind::Generic,
        ),
        (
            json!({"message":"unavailable","codexErrorInfo":"rateLimitExceeded","retryAfterMs":"1550"}),
            FailureKind::RateLimit {
                retry_after_ms: Some(1550),
            },
        ),
        (
            json!({"message":"unavailable","codexErrorInfo":{"timeout":{}}}),
            FailureKind::Timeout,
        ),
    ] {
        assert!(
            matches!(completed(&json!({"status":"failed","error":error}),None).unwrap(),
            AgentOutcome::Failed {retryable:true,kind:actual,..} if actual==kind),
            "{error}"
        );
    }
    let (transport, peer) = tokio::io::duplex(64 * 1024);
    let fixture = tokio::spawn(async move {
        let mut ws = accept_async(peer).await.unwrap();
        init(&mut ws).await;
        start(&mut ws, "a").await;
        let turn = recv(&mut ws, "turn/start").await;
        reply(&mut ws, &turn, json!({"turn":{"id":"t"}})).await;
        send(&mut ws,json!({"method":"item/completed","params":{"threadId":"a","turnId":"t","item":{"type":"agentMessage","text":"done"}}})).await;
        send(&mut ws,json!({"method":"turn/completed","params":{"threadId":"a","turn":{"id":"t","status":"completed"}}})).await;
        let close = recv(&mut ws, "thread/unsubscribe").await;
        send(
            &mut ws,
            json!({"id":close["id"],"error":{"message":"fixture cleanup failure"}}),
        )
        .await;
    });
    let (tx, mut rx) = mpsc::channel(16);
    let result = run_stream(
        transport,
        AgentSpec::new("fixture"),
        tx,
        CancellationToken::new(),
    )
    .await;
    assert!(matches!(result, Ok(AgentOutcome::Completed{text,..}) if text=="done"));
    let mut cleanup_seen = false;
    while let Some(event) = rx.recv().await {
        cleanup_seen |= matches!(event,AgentEvent::Diagnostic {message} if message.contains("fixture cleanup failure"));
    }
    assert!(cleanup_seen);
    fixture.await.unwrap();
}
