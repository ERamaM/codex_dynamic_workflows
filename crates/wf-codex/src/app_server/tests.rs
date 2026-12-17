use super::*;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::DuplexStream;
use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};

type Socket = WebSocketStream<DuplexStream>;

#[path = "hardening_tests.rs"]
mod hardening;
#[path = "steering_tests.rs"]
mod steering;

async fn recv(ws: &mut Socket, method: &str) -> Value {
    let value: Value =
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(value["method"], method);
    value
}

async fn send(ws: &mut Socket, value: Value) {
    ws.send(Message::Text(value.to_string().into()))
        .await
        .unwrap();
}

async fn reply(ws: &mut Socket, request: &Value, result: Value) {
    send(ws, json!({"id":request["id"],"result":result})).await;
}

async fn init(ws: &mut Socket) {
    let init = recv(ws, "initialize").await;
    reply(ws, &init, json!({"userAgent":"codex/0.167.0"})).await;
    recv(ws, "initialized").await;
}

async fn start(ws: &mut Socket, thread: &str) {
    let open = recv(ws, "thread/start").await;
    assert_eq!(open["params"]["sandbox"], "read-only");
    assert_eq!(open["params"]["approvalPolicy"], "never");
    assert_eq!(
        open["params"]["config"]["mcp_servers.codex-wf.enabled"],
        false
    );
    assert_eq!(open["params"]["ephemeral"], true);
    reply(
        ws,
        &open,
        json!({
            "thread":{"id":thread}, "sandbox":{"type":"readOnly"},"approvalPolicy":"never",
            "model":"confirmed", "reasoningEffort":"high"
        }),
    )
    .await;
}

#[tokio::test]
async fn app_server_streams_activity_deltas_and_token_updates() {
    let (transport, peer) = tokio::io::duplex(64 * 1024);
    let (events, mut received) = mpsc::channel(32);
    let fixture = tokio::spawn(async move {
        let mut ws = accept_async(peer).await.unwrap();
        init(&mut ws).await;
        start(&mut ws, "a").await;
        let turn = recv(&mut ws, "turn/start").await;
        assert_eq!(turn["params"]["input"][0]["text"], "hello");
        assert_eq!(turn["params"]["outputSchema"]["type"], "object");
        reply(&mut ws, &turn, json!({"turn":{"id":"t"}})).await;
        for part in ["hello ", "world"] {
            send(&mut ws,json!({"method":"item/agentMessage/delta","params":{"threadId":"a","turnId":"t","itemId":"m","delta":part}})).await;
        }
        send(&mut ws,json!({"method":"thread/tokenUsage/updated","params":{"threadId":"a","turnId":"t","tokenUsage":{"total":{"inputTokens":17,"cachedInputTokens":10,"outputTokens":5,"reasoningOutputTokens":2}}}})).await;
        send(&mut ws,json!({"method":"item/completed","params":{"threadId":"a","turnId":"t","item":{"id":"m","type":"agentMessage","text":"hello world"}}})).await;
        send(&mut ws,json!({"method":"turn/completed","params":{"threadId":"a","turn":{"id":"t","status":"completed"}}})).await;
        let close = recv(&mut ws, "thread/unsubscribe").await;
        assert_eq!(close["params"]["threadId"], "a");
        reply(&mut ws, &close, json!({"status":"unsubscribed"})).await;
    });
    let mut spec = AgentSpec::new("hello");
    spec.schema = Some(json!({"type":"object"}));
    let outcome = run_stream(transport, spec, events, CancellationToken::new())
        .await
        .unwrap();
    assert!(matches!(outcome,AgentOutcome::Completed {text,..} if text=="hello world"));
    let mut seen = Vec::new();
    while let Some(event) = received.recv().await {
        seen.push(serde_json::to_value(event).unwrap());
    }
    assert!(
        seen.iter()
            .any(|event| event["type"] == "activity_delta" && event["delta"] == "hello world")
    );
    assert!(
        seen.iter()
            .any(|event| event["type"] == "usage_update" && event["cached_input"] == 10)
    );
    assert_eq!(
        seen.iter()
            .filter(|event| event["type"] == "tokens" && event["reasoning_output"] == 2)
            .count(),
        1
    );
    assert!(seen.iter().any(|event| event["type"] == "started"
        && event["effective_model"] == "confirmed"
        && event["effective_effort"] == "high"));
    fixture.await.unwrap();
}

#[tokio::test]
async fn app_server_backend_runs_parallel_agents_over_shared_connection() {
    let (transport, peer) = tokio::io::duplex(64 * 1024);
    let fixture = tokio::spawn(async move {
        let mut ws = accept_async(peer).await.unwrap();
        init(&mut ws).await;
        let first = recv(&mut ws, "thread/start").await;
        let second = recv(&mut ws, "thread/start").await;
        for request in [second, first] {
            let id = request["params"]["model"].as_str().unwrap();
            reply(
                &mut ws,
                &request,
                json!({
                    "thread":{"id":id},"sandbox":{"type":"readOnly"},"approvalPolicy":"never", "model":id
                }),
            )
            .await;
        }
        let first = recv(&mut ws, "turn/start").await;
        let second = recv(&mut ws, "turn/start").await;
        for request in [second, first] {
            let id = request["params"]["threadId"].as_str().unwrap();
            assert_eq!(request["params"]["input"][0]["text"], id);
            send(&mut ws,json!({"method":"item/completed","params":{"threadId":id,"turnId":"turn","item":{"type":"agentMessage","text":id}}})).await;
            reply(&mut ws, &request, json!({"turn":{"id":"turn"}})).await;
            send(&mut ws,json!({"method":"turn/completed","params":{"threadId":id,"turn":{"id":"turn","status":"completed"}}})).await;
        }
        for _ in 0..2 {
            let close = recv(&mut ws, "thread/unsubscribe").await;
            reply(&mut ws, &close, json!({"status":"unsubscribed"})).await;
        }
    });
    let client = Client::connect(transport, CancellationToken::new())
        .await
        .unwrap();
    let run = |id: &str| {
        let mut spec = AgentSpec::new(id);
        spec.model = Some(id.into());
        let (events, _rx) = mpsc::channel(16);
        run_agent(
            &client,
            Path::new("."),
            spec,
            events,
            CancellationToken::new(),
        )
    };
    let (first, second) = tokio::join!(run("first"), run("second"));
    assert!(matches!(first.unwrap(), AgentOutcome::Completed {text,..} if text=="first"));
    assert!(matches!(second.unwrap(), AgentOutcome::Completed {text,..} if text=="second"));
    client.close();
    fixture.await.unwrap();
}

#[tokio::test]
async fn app_server_interrupts_turn_on_cancel_and_cleans_up_on_drop() {
    let (transport, peer) = tokio::io::duplex(64 * 1024);
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let fixture = tokio::spawn(async move {
        let mut ws = accept_async(peer).await.unwrap();
        init(&mut ws).await;
        start(&mut ws, "a").await;
        let turn = recv(&mut ws, "turn/start").await;
        reply(&mut ws, &turn, json!({"turn":{"id":"t"}})).await;
        stop.cancel();
        let interrupt = recv(&mut ws, "turn/interrupt").await;
        assert_eq!(interrupt["params"], json!({"threadId":"a","turnId":"t"}));
        reply(&mut ws, &interrupt, json!({})).await;
        send(&mut ws,json!({"method":"turn/completed","params":{"threadId":"a","turn":{"id":"t","status":"interrupted"}}})).await;
        let close = recv(&mut ws, "thread/unsubscribe").await;
        assert_eq!(close["params"]["threadId"], "a");
        reply(&mut ws, &close, json!({"status":"unsubscribed"})).await;
        assert!(matches!(ws.next().await, Some(Ok(Message::Close(_)))));
    });
    let (events, _rx) = mpsc::channel(16);
    let outcome = run_stream(transport, AgentSpec::new("cancel"), events, cancel)
        .await
        .unwrap();
    assert!(matches!(outcome, AgentOutcome::Stopped));
    fixture.await.unwrap();
}

#[test]
fn upstream_usage_limit_preserves_structured_absolute_reset() {
    let normalized = upstream_error(&json!({
        "codexErrorInfo": {"usageLimitExceeded": {"resetsAt": 1_790_000_000_000u64}},
        "message": "usage limit reached"
    }));
    assert!(matches!(
        crate::events::failure_kind(&normalized, "usage limit reached"),
        FailureKind::UsageLimit {
            reset_utc_ms: 1_790_000_000_000
        }
    ));
    assert!(matches!(
        crate::events::failure_kind(
            &upstream_error(&json!({"codexErrorInfo": "authenticationError"})),
            "failed"
        ),
        FailureKind::Authentication
    ));
}

#[tokio::test]
async fn app_server_captures_confirmed_effective_model_and_effort() {
    let (transport, peer) = tokio::io::duplex(64 * 1024);
    let fixture = tokio::spawn(async move {
        let mut ws = accept_async(peer).await.unwrap();
        init(&mut ws).await;
        let open = recv(&mut ws, "thread/start").await;
        assert_eq!(open["params"]["model"], "requested");
        assert_eq!(open["params"]["config"]["model_reasoning_effort"], "low");
        reply(
            &mut ws,
            &open,
            json!({
                "thread":{"id":"a"},"sandbox":{"type":"readOnly"},"approvalPolicy":"never",
                "model":"confirmed","reasoningEffort":"high"
            }),
        )
        .await;
        let turn = recv(&mut ws, "turn/start").await;
        reply(&mut ws, &turn, json!({"turn":{"id":"t"}})).await;
        send(&mut ws,json!({"method":"turn/completed","params":{"threadId":"a","turn":{"id":"t","status":"failed","error":{"message":"usage limit","codexErrorInfo":"usageLimitExceeded"}}}})).await;
        let close = recv(&mut ws, "thread/unsubscribe").await;
        reply(&mut ws, &close, json!({"status":"unsubscribed"})).await;
    });
    let mut spec = AgentSpec::new("hello");
    spec.model = Some("requested".into());
    spec.effort = Some("low".into());
    let (events, mut rx) = mpsc::channel(16);
    let result = run_stream(transport, spec, events, CancellationToken::new())
        .await
        .unwrap();
    assert!(matches!(
        result,
        AgentOutcome::Failed {
            kind: FailureKind::QuotaExhausted,
            ..
        }
    ));
    assert!(
        matches!(rx.recv().await, Some(AgentEvent::Started {effective_model:Some(model),effective_effort:Some(effort),..}) if model=="confirmed" && effort=="high")
    );
    fixture.await.unwrap();
}

#[tokio::test]
async fn app_server_refuses_a_thread_with_broader_sandbox_before_turn_start() {
    let (transport, peer) = tokio::io::duplex(64 * 1024);
    let fixture = tokio::spawn(async move {
        let mut ws = accept_async(peer).await.unwrap();
        init(&mut ws).await;
        let open = recv(&mut ws, "thread/start").await;
        reply(
            &mut ws,
            &open,
            json!({"thread":{"id":"a"},"sandbox":{"type":"workspaceWrite"}}),
        )
        .await;
        let close = recv(&mut ws, "thread/unsubscribe").await;
        reply(&mut ws, &close, json!({"status":"unsubscribed"})).await;
    });
    let (events, _rx) = mpsc::channel(16);
    let error = run_stream(
        transport,
        AgentSpec::new("hello"),
        events,
        CancellationToken::new(),
    )
    .await
    .unwrap_err();
    assert!(error.contains("broader sandbox"));
    fixture.await.unwrap();
}

#[tokio::test]
async fn app_server_session_charges_only_the_increment_for_each_turn() {
    use wf_core::AgentSession;

    let (transport, peer) = tokio::io::duplex(64 * 1024);
    let fixture = tokio::spawn(async move {
        let mut ws = accept_async(peer).await.unwrap();
        init(&mut ws).await;
        start(&mut ws, "same-thread").await;
        for (id, input, total) in [("t1", "draft", 17), ("t2", "refine", 25)] {
            let turn = recv(&mut ws, "turn/start").await;
            assert_eq!(turn["params"]["threadId"], "same-thread");
            assert_eq!(turn["params"]["input"][0]["text"], input);
            reply(&mut ws, &turn, json!({"turn":{"id":id}})).await;
            send(&mut ws,json!({"method":"thread/tokenUsage/updated","params":{"threadId":"same-thread","turnId":id,"tokenUsage":{"total":{"inputTokens":total,"cachedInputTokens":total-10,"outputTokens":5,"reasoningOutputTokens":2}}}})).await;
            send(&mut ws,json!({"method":"item/completed","params":{"threadId":"same-thread","turnId":id,"item":{"id":"m","type":"agentMessage","text":input}}})).await;
            send(&mut ws,json!({"method":"turn/completed","params":{"threadId":"same-thread","turn":{"id":id,"status":"completed"}}})).await;
        }
        let close = recv(&mut ws, "thread/unsubscribe").await;
        reply(&mut ws, &close, json!({"status":"unsubscribed"})).await;
    });
    let client = Client::connect(transport, CancellationToken::new())
        .await
        .unwrap();
    let thread = open_thread(&client, Path::new("."), &AgentSpec::new(""))
        .await
        .unwrap();
    let session = session::Session::new(client.clone(), thread, None);
    for (prompt, input, cached, output) in [("draft", 17, 7, 5), ("refine", 8, 8, 0)] {
        let (tx, mut rx) = mpsc::channel(16);
        let result = session
            .send(
                wf_core::AgentTurn {
                    prompt: prompt.into(),
                    schema: None,
                    model: None,
                    effort: None,
                    agent_id: None,
                },
                tx,
                CancellationToken::new(),
            )
            .await;
        assert!(matches!(result, AgentOutcome::Completed {text, ..} if text == prompt));
        let mut deltas = Vec::new();
        while let Some(event) = rx.recv().await {
            if let AgentEvent::Tokens { usage } | AgentEvent::UsageUpdate { usage } = event {
                deltas.push((usage.input, usage.cached_input, usage.output));
            }
        }
        assert_eq!(deltas, [(input, cached, output); 2]);
    }
    session.close().await.unwrap();
    client.shutdown().await;
    fixture.await.unwrap();
}

use std::sync::Mutex;
use wf_core::{ApprovalDecision, ApprovalHandler, ApprovalRequest};
#[derive(Default)]
struct Approve(Mutex<Vec<ApprovalRequest>>);
impl ApprovalHandler for Approve {
    fn review(
        &self,
        request: ApprovalRequest,
        _: CancellationToken,
    ) -> BackendFuture<'_, ApprovalDecision> {
        Box::pin(async move {
            self.0.lock().unwrap().push(request);
            ApprovalDecision::ApproveOnce
        })
    }
}

#[tokio::test]
async fn no_approval_path_ever_enables_danger_full_access() {
    let (transport, peer) = tokio::io::duplex(64 * 1024);
    let fixture = tokio::spawn(async move {
        let mut ws = accept_async(peer).await.unwrap();
        let hello = recv(&mut ws, "initialize").await;
        assert_eq!(
            hello["params"]["capabilities"]["requiredHumanApproval"],
            true
        );
        reply(&mut ws, &hello, json!({"userAgent":"codex/0.167.0"})).await;
        recv(&mut ws, "initialized").await;
        let open = recv(&mut ws, "thread/start").await;
        let policy = &open["params"]["approvalPolicy"];
        assert_eq!(open["params"]["sandbox"], "read-only");
        assert_eq!(
            policy["granular"],
            json!({
                "sandbox_approval":false,"rules":true,"skill_approval":false,
                "request_permissions":false,"mcp_elicitations":false,
            })
        );
        assert_eq!(open["params"]["approvalsReviewer"], "user");
        reply(&mut ws,&open,json!({"thread":{"id":"a"},"sandbox":{"type":"readOnly"},"approvalPolicy":policy,"approvalsReviewer":"user"})).await;
        let turn = recv(&mut ws, "turn/start").await;
        assert!(turn["params"].get("sandboxPolicy").is_none());
        reply(&mut ws, &turn, json!({"turn":{"id":"t"}})).await;

        let command = "item/commandExecution/requestApproval";
        for (id, method, turn_id, network, expected) in [
            (50, command, "t", Value::Null, "accept"),
            (
                51,
                command,
                "t",
                json!({"host":"example.invalid"}),
                "decline",
            ),
            (
                52,
                "item/fileChange/requestApproval",
                "t",
                Value::Null,
                "decline",
            ),
            (53, command, "other-turn", Value::Null, "decline"),
        ] {
            send(
                &mut ws,
                json!({"id":id,"method":method,"params":{
                    "threadId":"a","turnId":turn_id,"kind":"command","command":"git status",
                    "cwd":"/workspace","networkApprovalContext":network
                }}),
            )
            .await;
            let frame: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(frame, json!({"id":id,"result":{"decision":expected}}));
        }
        send(&mut ws,json!({"method":"item/completed","params":{"threadId":"a","turnId":"t","item":{"id":"m","type":"agentMessage","text":"done"}}})).await;
        send(&mut ws,json!({"method":"turn/completed","params":{"threadId":"a","turn":{"id":"t","status":"completed"}}})).await;
        let close = recv(&mut ws, "thread/unsubscribe").await;
        reply(&mut ws, &close, json!({"status":"unsubscribed"})).await;
    });
    let handler = Arc::new(Approve::default());
    let mut client =
        Client::connect_with_approvals(transport, CancellationToken::new(), Some(handler.clone()))
            .await
            .unwrap();
    let trace_dir = tempfile::tempdir().unwrap();
    client.traces = Some(trace_dir.path().into());
    let mut spec = AgentSpec::new("git status");
    spec.agent_id = Some("agent-14".into());
    let (tx, mut rx) = mpsc::channel(32);
    assert!(matches!(
        run_agent(&client, Path::new("."), spec, tx, CancellationToken::new()).await,
        Ok(AgentOutcome::Completed { .. })
    ));
    client.shutdown().await;
    fixture.await.unwrap();
    let trace = std::fs::read_to_string(trace_dir.path().join("agent-14.jsonl")).unwrap();
    assert!(trace.contains("turn/completed") && trace.contains("requestApproval"));
    assert!(!trace.contains("other-turn"));
    let mut waits = vec![];
    while let Some(event) = rx.recv().await {
        if let AgentEvent::ApprovalWait { pending } = event {
            waits.push(pending);
        }
    }
    assert_eq!(waits, [true, false, true, false, true, false]);
    let seen = handler.0.lock().unwrap();
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[0].agent_id, "agent-14");
    assert!(seen[0].blocked.is_none());
    assert!(seen[1..].iter().all(|request| request.blocked.is_some()));
}
