use super::*;
use wf_core::{AgentEvent, AgentOutcome, SteerReceipt, SteerRequest};

async fn wait_for_tool_call(events: &mut mpsc::Receiver<AgentEvent>) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while let Some(event) = events.recv().await {
            if matches!(event, AgentEvent::ToolCall { .. }) {
                return;
            }
        }
        panic!("event stream ended before the live-turn marker");
    })
    .await
    .unwrap();
}

async fn send_steer(steering: &mpsc::Sender<SteerRequest>, message: &str) -> SteerReceipt {
    let (reply, receipt) = tokio::sync::oneshot::channel();
    steering
        .send(SteerRequest {
            message: message.into(),
            reply,
        })
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), receipt)
        .await
        .unwrap()
        .unwrap()
}

async fn live_marker(ws: &mut Socket, thread: &str, turn: &str) {
    send(
        ws,
        json!({"method":"item/started","params":{
            "threadId":thread,"turnId":turn,
            "item":{"type":"commandExecution","command":"marker"}
        }}),
    )
    .await;
}

async fn start_turn(ws: &mut Socket, thread: &str, turn: &str) {
    start(ws, thread).await;
    let request = recv(ws, "turn/start").await;
    reply(ws, &request, json!({"turn":{"id":turn}})).await;
    live_marker(ws, thread, turn).await;
}

async fn complete_turn(ws: &mut Socket, thread: &str, turn: &str, text: &str) {
    send(
        ws,
        json!({"method":"item/completed","params":{
            "threadId":thread,"turnId":turn,
            "item":{"id":"m","type":"agentMessage","text":text}
        }}),
    )
    .await;
    send(
        ws,
        json!({"method":"turn/completed","params":{
            "threadId":thread,"turn":{"id":turn,"status":"completed"}
        }}),
    )
    .await;
}

async fn unsubscribe(ws: &mut Socket, thread: &str) {
    let close = recv(ws, "thread/unsubscribe").await;
    assert_eq!(close["params"]["threadId"], thread);
    reply(ws, &close, json!({"status":"unsubscribed"})).await;
}

async fn collect_events(mut events: mpsc::Receiver<AgentEvent>) -> String {
    let mut serialized = String::new();
    while let Some(event) = events.recv().await {
        serialized.push_str(&serde_json::to_string(&event).unwrap());
    }
    serialized
}

#[tokio::test]
async fn controlled_steer_correlates_expected_turn_and_keeps_text_private() {
    let secret = "steer-secret-payload";
    let (transport, peer) = tokio::io::duplex(64 * 1024);
    let fixture = tokio::spawn(async move {
        let mut ws = accept_async(peer).await.unwrap();
        init(&mut ws).await;
        start_turn(&mut ws, "a", "turn-a").await;
        let steer = recv(&mut ws, "turn/steer").await;
        assert_eq!(steer["params"]["threadId"], "a");
        assert_eq!(steer["params"]["expectedTurnId"], "turn-a");
        assert!(steer["params"].get("turnId").is_none());
        assert_eq!(steer["params"]["input"][0]["type"], "text");
        assert_eq!(steer["params"]["input"][0]["text"], secret);
        assert_eq!(steer["params"]["input"][0]["text_elements"], json!([]));
        reply(&mut ws, &steer, json!({"turnId":"turn-a"})).await;
        complete_turn(&mut ws, "a", "turn-a", "done").await;
        unsubscribe(&mut ws, "a").await;
    });
    let (events, mut received) = mpsc::channel(32);
    let (steering, steering_rx) = mpsc::channel(4);
    let run = tokio::spawn(run_stream_controlled(
        transport,
        AgentSpec::new("hello"),
        events,
        CancellationToken::new(),
        steering_rx,
    ));
    wait_for_tool_call(&mut received).await;
    assert_eq!(send_steer(&steering, secret).await, SteerReceipt::Accepted);
    let outcome = run.await.unwrap().unwrap();
    assert!(matches!(outcome, AgentOutcome::Completed { text, .. } if text == "done"));
    let serialized = collect_events(received).await;
    assert!(!serialized.contains(secret), "{serialized}");
    fixture.await.unwrap();
}

#[tokio::test]
async fn controlled_steer_rejects_a_different_acknowledged_turn_without_retry() {
    let (transport, peer) = tokio::io::duplex(64 * 1024);
    let fixture = tokio::spawn(async move {
        let mut ws = accept_async(peer).await.unwrap();
        init(&mut ws).await;
        start_turn(&mut ws, "a", "turn-a").await;
        let steer = recv(&mut ws, "turn/steer").await;
        assert_eq!(steer["params"]["expectedTurnId"], "turn-a");
        reply(&mut ws, &steer, json!({"turnId":"turn-b"})).await;
        complete_turn(&mut ws, "a", "turn-a", "done").await;
        unsubscribe(&mut ws, "a").await;
    });
    let (events, mut received) = mpsc::channel(32);
    let (steering, steering_rx) = mpsc::channel(4);
    let run = tokio::spawn(run_stream_controlled(
        transport,
        AgentSpec::new("hello"),
        events,
        CancellationToken::new(),
        steering_rx,
    ));
    wait_for_tool_call(&mut received).await;
    assert_eq!(
        send_steer(&steering, "redirect").await,
        SteerReceipt::Uncertain
    );
    let outcome = run.await.unwrap().unwrap();
    assert!(matches!(outcome, AgentOutcome::Completed { text, .. } if text == "done"));
    fixture.await.unwrap();
}

#[tokio::test]
async fn controlled_steer_ending_turn_before_ack_is_uncertain_and_not_replayed() {
    let (transport, peer) = tokio::io::duplex(64 * 1024);
    let fixture = tokio::spawn(async move {
        let mut ws = accept_async(peer).await.unwrap();
        init(&mut ws).await;
        start_turn(&mut ws, "a", "turn-a").await;
        let steer = recv(&mut ws, "turn/steer").await;
        complete_turn(&mut ws, "a", "turn-a", "done").await;
        reply(&mut ws, &steer, json!({"turnId":"turn-a"})).await;
        unsubscribe(&mut ws, "a").await;
    });
    let (events, mut received) = mpsc::channel(32);
    let (steering, steering_rx) = mpsc::channel(4);
    let run = tokio::spawn(run_stream_controlled(
        transport,
        AgentSpec::new("hello"),
        events,
        CancellationToken::new(),
        steering_rx,
    ));
    wait_for_tool_call(&mut received).await;
    assert_eq!(
        send_steer(&steering, "redirect").await,
        SteerReceipt::Uncertain
    );
    let outcome = run.await.unwrap().unwrap();
    assert!(matches!(outcome, AgentOutcome::Completed { text, .. } if text == "done"));
    fixture.await.unwrap();
}

#[tokio::test]
async fn controlled_steer_errors_change_only_the_receipt() {
    let secret = "private-error-echo";
    for (error, expected) in [
        (
            json!({"code":"invalid_input","message":format!("rejected {secret}")}),
            SteerReceipt::Rejected,
        ),
        (
            json!({"code":"unsupported","message":"unsupported method turn/steer"}),
            SteerReceipt::Unsupported,
        ),
    ] {
        let (transport, peer) = tokio::io::duplex(64 * 1024);
        let fixture_secret = secret.to_owned();
        let fixture = tokio::spawn(async move {
            let mut ws = accept_async(peer).await.unwrap();
            init(&mut ws).await;
            start_turn(&mut ws, "a", "turn-a").await;
            let steer = recv(&mut ws, "turn/steer").await;
            assert_eq!(steer["params"]["input"][0]["text"], fixture_secret);
            send(&mut ws, json!({"id":steer["id"],"error":error})).await;
            complete_turn(&mut ws, "a", "turn-a", "done").await;
            unsubscribe(&mut ws, "a").await;
        });
        let (events, mut received) = mpsc::channel(32);
        let (steering, steering_rx) = mpsc::channel(4);
        let run = tokio::spawn(run_stream_controlled(
            transport,
            AgentSpec::new("hello"),
            events,
            CancellationToken::new(),
            steering_rx,
        ));
        wait_for_tool_call(&mut received).await;
        assert_eq!(send_steer(&steering, secret).await, expected);
        let outcome = run.await.unwrap().unwrap();
        assert!(matches!(outcome, AgentOutcome::Completed { text, .. } if text == "done"));
        let serialized = collect_events(received).await;
        assert!(!serialized.contains(secret), "{serialized}");
        assert!(!serialized.contains("unsupported method"));
        fixture.await.unwrap();
    }
}

#[tokio::test]
async fn controlled_steer_before_live_turn_is_rejected_without_sending() {
    let (transport, peer) = tokio::io::duplex(64 * 1024);
    let (opened_tx, opened_rx) = tokio::sync::oneshot::channel();
    let (proceed_tx, proceed_rx) = tokio::sync::oneshot::channel();
    let fixture = tokio::spawn(async move {
        let mut ws = accept_async(peer).await.unwrap();
        init(&mut ws).await;
        start(&mut ws, "a").await;
        let turn = recv(&mut ws, "turn/start").await;
        opened_tx.send(()).unwrap();
        proceed_rx.await.unwrap();
        reply(&mut ws, &turn, json!({"turn":{"id":"turn-a"}})).await;
        complete_turn(&mut ws, "a", "turn-a", "done").await;
        unsubscribe(&mut ws, "a").await;
    });
    let (events, _received) = mpsc::channel(32);
    let (steering, steering_rx) = mpsc::channel(4);
    let run = tokio::spawn(run_stream_controlled(
        transport,
        AgentSpec::new("hello"),
        events,
        CancellationToken::new(),
        steering_rx,
    ));
    opened_rx.await.unwrap();
    assert_eq!(
        send_steer(&steering, "too early").await,
        SteerReceipt::Rejected
    );
    proceed_tx.send(()).unwrap();
    let outcome = run.await.unwrap().unwrap();
    assert!(matches!(outcome, AgentOutcome::Completed { text, .. } if text == "done"));
    fixture.await.unwrap();
}

#[tokio::test]
async fn controlled_steer_cancelled_while_pending_is_uncertain() {
    let (transport, peer) = tokio::io::duplex(64 * 1024);
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let fixture = tokio::spawn(async move {
        let mut ws = accept_async(peer).await.unwrap();
        init(&mut ws).await;
        start_turn(&mut ws, "a", "turn-a").await;
        let _steer = recv(&mut ws, "turn/steer").await;
        stop.cancel();
        let interrupt = recv(&mut ws, "turn/interrupt").await;
        assert_eq!(
            interrupt["params"],
            json!({"threadId":"a","turnId":"turn-a"})
        );
        reply(&mut ws, &interrupt, json!({})).await;
        send(
            &mut ws,
            json!({"method":"turn/completed","params":{
                "threadId":"a","turn":{"id":"turn-a","status":"interrupted"}
            }}),
        )
        .await;
        unsubscribe(&mut ws, "a").await;
    });
    let (events, mut received) = mpsc::channel(32);
    let (steering, steering_rx) = mpsc::channel(4);
    let run = tokio::spawn(run_stream_controlled(
        transport,
        AgentSpec::new("hello"),
        events,
        cancel,
        steering_rx,
    ));
    wait_for_tool_call(&mut received).await;
    assert_eq!(
        send_steer(&steering, "cancel me").await,
        SteerReceipt::Uncertain
    );
    let outcome = run.await.unwrap().unwrap();
    assert!(matches!(outcome, AgentOutcome::Stopped));
    fixture.await.unwrap();
}

async fn two_turn_fixture(peer: DuplexStream) {
    let mut ws = accept_async(peer).await.unwrap();
    init(&mut ws).await;
    let first = recv(&mut ws, "thread/start").await;
    let second = recv(&mut ws, "thread/start").await;
    for open in [&first, &second] {
        let thread = open["params"]["model"].as_str().unwrap();
        reply(
            &mut ws,
            open,
            json!({"thread":{"id":thread},"sandbox":{"type":"readOnly"},
                "approvalPolicy":"never"}),
        )
        .await;
    }
    let mut turns = Vec::new();
    for _ in 0..2 {
        let turn = recv(&mut ws, "turn/start").await;
        let thread = turn["params"]["threadId"].as_str().unwrap().to_owned();
        let id = format!("turn-{thread}");
        reply(&mut ws, &turn, json!({"turn":{"id":id}})).await;
        turns.push(thread);
    }
    for thread in &turns {
        live_marker(&mut ws, thread, &format!("turn-{thread}")).await;
    }
    for _ in 0..2 {
        let steer = recv(&mut ws, "turn/steer").await;
        let thread = steer["params"]["threadId"].as_str().unwrap().to_owned();
        let message = steer["params"]["input"][0]["text"].as_str().unwrap();
        assert_eq!(message, format!("steer {thread}"));
        assert_eq!(steer["params"]["expectedTurnId"], format!("turn-{thread}"));
        reply(&mut ws, &steer, json!({"turnId":format!("turn-{thread}")})).await;
    }
    for thread in &turns {
        complete_turn(&mut ws, thread, &format!("turn-{thread}"), thread).await;
    }
    let mut pending = turns;
    while !pending.is_empty() {
        let close = recv(&mut ws, "thread/unsubscribe").await;
        let index = pending
            .iter()
            .position(|thread| close["params"]["threadId"] == *thread)
            .unwrap();
        pending.swap_remove(index);
        reply(&mut ws, &close, json!({"status":"unsubscribed"})).await;
    }
}

#[tokio::test]
async fn controlled_steer_channels_are_bound_to_each_run_turn() {
    let (transport, peer) = tokio::io::duplex(64 * 1024);
    let fixture = tokio::spawn(two_turn_fixture(peer));
    let client = Client::connect(transport, CancellationToken::new())
        .await
        .unwrap();
    let mut first_spec = AgentSpec::new("hello");
    first_spec.model = Some("first".into());
    let mut second_spec = AgentSpec::new("hello");
    second_spec.model = Some("second".into());
    let (first_events, mut first_received) = mpsc::channel(32);
    let (first_steering, first_rx) = mpsc::channel(4);
    let (second_events, mut second_received) = mpsc::channel(32);
    let (second_steering, second_rx) = mpsc::channel(4);
    let first = run_agent_with_steering(
        &client,
        Path::new("."),
        first_spec,
        first_events,
        CancellationToken::new(),
        Some(first_rx),
    );
    let second = run_agent_with_steering(
        &client,
        Path::new("."),
        second_spec,
        second_events,
        CancellationToken::new(),
        Some(second_rx),
    );
    tokio::pin!(first);
    tokio::pin!(second);
    let drive = async {
        tokio::join!(
            wait_for_tool_call(&mut first_received),
            wait_for_tool_call(&mut second_received)
        );
        let (first_receipt, second_receipt) = tokio::join!(
            send_steer(&first_steering, "steer first"),
            send_steer(&second_steering, "steer second")
        );
        assert_eq!(first_receipt, SteerReceipt::Accepted);
        assert_eq!(second_receipt, SteerReceipt::Accepted);
    };
    let (first_outcome, second_outcome, ()) = tokio::join!(first, second, drive);
    assert!(
        matches!(first_outcome.unwrap(), AgentOutcome::Completed { text, .. } if text == "first")
    );
    assert!(
        matches!(second_outcome.unwrap(), AgentOutcome::Completed { text, .. } if text == "second")
    );
    client.shutdown().await;
    fixture.await.unwrap();
}
