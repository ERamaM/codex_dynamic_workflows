#![allow(clippy::unwrap_used)] // In-memory protocol fixtures and assertions only.

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::{accept_async, tungstenite::Message};
use wf_core::{SessionRequest, SessionResponse, SessionStatus};

async fn exchange(
    client: tokio::io::DuplexStream,
    request: &SessionRequest,
) -> Result<SessionResponse, String> {
    crate::session_rpc::exchange(client, request, &mut false).await
}

fn request(message: Option<&str>) -> SessionRequest {
    match message {
        Some(message) => SessionRequest::Queue {
            home: "unused".into(),
            socket: "unused".into(),
            thread_id: "known-thread".into(),
            message: message.into(),
        },
        None => SessionRequest::State {
            home: "unused".into(),
            socket: "unused".into(),
            thread_id: "known-thread".into(),
        },
    }
}
async fn mock_server(io: tokio::io::DuplexStream, response: Value, expected_method: &str) {
    let mut ws = accept_async(io).await.unwrap();
    let init: Value =
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(init["method"], "initialize");
    ws.send(Message::Text(
        json!({"id":init["id"],"result":{}}).to_string().into(),
    ))
    .await
    .unwrap();
    let ready: Value =
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(ready["method"], "initialized");
    let call: Value =
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(call["method"], expected_method);
    assert_eq!(call["params"]["threadId"], "known-thread");
    assert!(call.get("jsonrpc").is_none());
    if expected_method == "thread/queue/add" {
        assert_eq!(call["params"]["input"][0]["text"], "exact data café\nline");
        assert!(
            call["params"]["clientUserMessageId"]
                .as_str()
                .is_some_and(|id| !id.is_empty())
        );
    } else {
        assert_eq!(call["params"]["includeTurns"], false);
    }
    ws.send(Message::Text(
        json!({"id":call["id"],"result":response})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
}
#[tokio::test]
async fn queue_wire_never_resumes_and_preserves_exact_message() {
    let (client, server) = tokio::io::duplex(128 * 1024);
    let message = request(Some("exact data café\nline"));
    let (actual, ()) = tokio::join!(
        exchange(client, &message),
        mock_server(server, json!({}), "thread/queue/add")
    );
    assert_eq!(actual.unwrap(), SessionResponse::Queued);
}
#[tokio::test]
async fn session_state_wire_maps_closed_busy_idle_and_rejects_unknown() {
    for (kind, expected) in [
        ("idle", Some(SessionStatus::Idle)),
        ("active", Some(SessionStatus::Busy)),
        ("notLoaded", Some(SessionStatus::Closed)),
        ("systemError", None),
        ("new-unknown-state", None),
    ] {
        let (client, server) = tokio::io::duplex(128 * 1024);
        let request = request(None);
        let (actual, ()) = tokio::join!(
            exchange(client, &request),
            mock_server(
                server,
                json!({"thread":{"id":"known-thread","status":{"type":kind}}}),
                "thread/read"
            )
        );
        if let Some(expected) = expected {
            assert_eq!(actual.unwrap(), SessionResponse::State(expected));
        } else {
            assert!(actual.is_err());
        }
    }
}
#[tokio::test]
async fn session_state_rejects_a_different_thread_in_response() {
    let (client, server) = tokio::io::duplex(128 * 1024);
    let request = request(None);
    let (actual, ()) = tokio::join!(
        exchange(client, &request),
        mock_server(
            server,
            json!({"thread":{"id":"other","status":{"type":"idle"}}}),
            "thread/read"
        )
    );
    assert!(actual.is_err());
}

#[tokio::test]
async fn session_rpc_ignores_server_requests_with_same_id_and_handles_busy_stream() {
    for unrelated_frames in [0, 300] {
        let (client, server) = tokio::io::duplex(128 * 1024);
        let server = async {
            let mut ws = accept_async(server).await.unwrap();
            let _: Message = ws.next().await.unwrap().unwrap();
            for i in 0..unrelated_frames {
                ws.send(Message::Text(
                    json!({"method":"status/changed","params":{"index":i}})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
            }
            for frame in [
                json!({"method":"server/request","id":1}),
                json!({"id":1,"result":{}}),
            ] {
                ws.send(Message::Text(frame.to_string().into()))
                    .await
                    .unwrap();
            }
            if let Some(Ok(_)) = ws.next().await {
                let _: Message = ws.next().await.unwrap().unwrap();
                ws.send(Message::Text(json!({"id":2,"result":{"thread":{"id":"known-thread","status":{"type":"active"}}}}).to_string().into())).await.unwrap();
            }
        };
        let state = request(None);
        let (actual, ()) = tokio::join!(exchange(client, &state), server);
        assert_eq!(actual.unwrap(), SessionResponse::State(SessionStatus::Busy));
    }
}

fn combined(lease: Option<wf_core::SessionLease>) -> SessionRequest {
    SessionRequest::DeliverIfIdle {
        home: "unused".into(),
        socket: "unused".into(),
        thread_id: "known-thread".into(),
        message: "exact queued content".into(),
        lease,
    }
}

async fn read_and_queue_fixture(
    io: tokio::io::DuplexStream,
    kind: &str,
    queue: bool,
    release: Option<std::fs::File>,
) {
    async fn recv(ws: &mut tokio_tungstenite::WebSocketStream<tokio::io::DuplexStream>) -> Value {
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap()
    }
    async fn reply(
        ws: &mut tokio_tungstenite::WebSocketStream<tokio::io::DuplexStream>,
        request: &Value,
        result: Value,
    ) {
        ws.send(Message::Text(
            json!({"id":request["id"],"result":result})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    }
    let mut ws = accept_async(io).await.unwrap();
    let initialize = recv(&mut ws).await;
    assert_eq!(initialize["method"], "initialize");
    reply(&mut ws, &initialize, json!({})).await;
    assert_eq!(recv(&mut ws).await["method"], "initialized");
    let read = recv(&mut ws).await;
    assert_eq!(read["method"], "thread/read");
    assert_eq!(read["params"]["threadId"], "known-thread");
    drop(release);
    reply(
        &mut ws,
        &read,
        json!({"thread":{"id":"known-thread","status":{"type":kind}}}),
    )
    .await;
    if queue {
        let queued = recv(&mut ws).await;
        assert_eq!(queued["method"], "thread/queue/add");
        assert_ne!(read["id"], queued["id"]);
        assert_eq!(queued["params"]["threadId"], "known-thread");
        assert_eq!(queued["params"]["input"][0]["text"], "exact queued content");
        reply(&mut ws, &queued, json!({})).await;
    }
    assert!(matches!(ws.next().await, Some(Ok(Message::Close(_)))));
}

#[tokio::test]
async fn deliver_if_idle_checks_and_queues_in_single_rpc_exchange() {
    let (client, server) = tokio::io::duplex(128 * 1024);
    let request = combined(None);
    let (actual, ()) = tokio::join!(
        exchange(client, &request),
        read_and_queue_fixture(server, "idle", true, None)
    );
    assert_eq!(actual.unwrap(), SessionResponse::Delivered);
}

#[tokio::test]
async fn deliver_if_idle_does_not_queue_when_busy_or_closed() {
    for (kind, expected) in [
        ("active", SessionResponse::Busy),
        ("notLoaded", SessionResponse::Closed),
    ] {
        let (client, server) = tokio::io::duplex(128 * 1024);
        let request = combined(None);
        let (actual, ()) = tokio::join!(
            exchange(client, &request),
            read_and_queue_fixture(server, kind, false, None)
        );
        assert_eq!(actual.unwrap(), expected);
    }
}

#[tokio::test]
async fn deliver_if_idle_rechecks_frontend_lease_after_read() {
    let (client, server) = tokio::io::duplex(128 * 1024);
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("host.lock");
    let lock = std::fs::File::create(&path).unwrap();
    lock.try_lock().unwrap();
    let request = combined(Some(wf_core::SessionLease::new(path)));
    let (actual, ()) = tokio::join!(
        exchange(client, &request),
        read_and_queue_fixture(server, "idle", false, Some(lock))
    );
    assert_eq!(actual.unwrap(), SessionResponse::Closed);
}
