#![allow(clippy::unwrap_used)] // In-memory protocol fixtures and assertions only.
use crate::session_rpc::exchange;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::{accept_async, tungstenite::Message};
use wf_core::{SessionRequest, SessionResponse, SessionStatus};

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
