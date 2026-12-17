//! In-memory simulated app-server protocol rehearsal for M14.5 T4.
//!
//! This module uses the real WebSocket client and protocol decoder over a
//! duplex transport. It never launches processes, opens sockets or connects to
//! sockets found in the environment.
use super::Client;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::task::JoinSet;
use tokio_tungstenite::{accept_async, tungstenite::Message};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // Independent simulated protocol assertions are part of the report.
pub struct SimulationReport {
    pub initialized: bool,
    pub server_version: String,
    pub thread_ownership_enforced: bool,
    pub foreign_session_rejected: bool,
    pub foreign_rejection_message: Option<String>,
    pub steer_supported: bool,
    pub notifications_delivered: Vec<String>,
    pub cross_session_notifications: usize,
    pub session_isolation: bool,
    pub private_server: bool,
    pub auto_connect_discovered_sockets: bool,
}

type Ownership = Arc<Mutex<HashMap<String, usize>>>;

struct SimReply {
    result: Result<Value, Value>,
    notifications: Vec<Value>,
}

impl SimReply {
    fn ok(result: Value) -> Self {
        Self {
            result: Ok(result),
            notifications: Vec::new(),
        }
    }

    fn error(code: &str, message: &str) -> Self {
        Self {
            result: Err(json!({"code": code, "message": message})),
            notifications: Vec::new(),
        }
    }
}

fn owns(ownership: &Ownership, thread: &str, session: usize) -> bool {
    ownership
        .lock()
        .ok()
        .and_then(|map| map.get(thread).copied())
        == Some(session)
}

async fn send_reply(
    socket: &mut tokio_tungstenite::WebSocketStream<tokio::io::DuplexStream>,
    id: Option<&Value>,
    reply: SimReply,
) -> Result<(), String> {
    if let Some(id) = id {
        let frame = match reply.result {
            Ok(result) => json!({"id": id, "result": result}),
            Err(error) => json!({"id": id, "error": error}),
        };
        socket
            .send(Message::Text(frame.to_string().into()))
            .await
            .map_err(|error| error.to_string())?;
    }
    for notification in reply.notifications {
        socket
            .send(Message::Text(notification.to_string().into()))
            .await
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[allow(clippy::too_many_lines)] // The simulated protocol table is intentionally explicit.
async fn simulate_server(
    peer: tokio::io::DuplexStream,
    session: usize,
    ownership: Ownership,
    sequence: Arc<AtomicU64>,
) -> Result<(), String> {
    let mut socket = accept_async(peer)
        .await
        .map_err(|error| error.to_string())?;
    let mut current_turn: Option<(String, String)> = None;
    while let Some(frame) = socket.next().await {
        let message = frame.map_err(|error| error.to_string())?;
        let text = match message {
            Message::Text(text) => text.to_string(),
            Message::Close(_) => break,
            Message::Ping(_) => {
                socket.flush().await.map_err(|error| error.to_string())?;
                continue;
            }
            Message::Pong(_) | Message::Binary(_) | Message::Frame(_) => continue,
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let Some(method) = value.get("method").and_then(Value::as_str) else {
            continue;
        };
        if method == "initialized" {
            continue;
        }
        let id = value.get("id");
        let params = &value["params"];
        let reply = match method {
            "initialize" => SimReply::ok(json!({"userAgent":"codex/0.167.0-simulated"})),
            "thread/start" => {
                let next = sequence.fetch_add(1, Ordering::Relaxed);
                let thread = format!("sim-thread-{next}");
                if let Ok(mut map) = ownership.lock() {
                    map.insert(thread.clone(), session);
                }
                SimReply::ok(json!({
                    "thread": {"id": thread},
                    "sandbox": {"type": "readOnly"},
                    "approvalPolicy": "never",
                    "model": "simulated",
                    "reasoningEffort": "medium"
                }))
            }
            "turn/start" => match params.get("threadId").and_then(Value::as_str) {
                Some(thread) if owns(&ownership, thread, session) => {
                    let next = sequence.fetch_add(1, Ordering::Relaxed);
                    let turn = format!("sim-turn-{next}");
                    current_turn = Some((thread.to_owned(), turn.clone()));
                    SimReply::ok(json!({"turn": {"id": turn}}))
                }
                Some(_) => {
                    SimReply::error("thread_ownership", "thread is owned by a different session")
                }
                None => SimReply::error("invalid_input", "turn/start needs threadId"),
            },
            "turn/steer" => match params.get("threadId").and_then(Value::as_str) {
                Some(thread) if owns(&ownership, thread, session) => {
                    let turn = params
                        .get("turnId")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .or_else(|| {
                            current_turn
                                .as_ref()
                                .filter(|(current, _)| current == thread)
                                .map(|(_, turn)| turn.clone())
                        });
                    match turn {
                        Some(turn) => SimReply {
                            result: Ok(json!({"turnId": turn})),
                            notifications: vec![
                                json!({
                                    "method": "item/agentMessage/delta",
                                    "params": {
                                        "threadId": thread,
                                        "turnId": turn,
                                        "itemId": "sim-item",
                                        "delta": "steered"
                                    }
                                }),
                                json!({
                                    "method": "turn/completed",
                                    "params": {
                                        "threadId": thread,
                                        "turn": {"id": turn, "status": "completed"}
                                    }
                                }),
                            ],
                        },
                        None => SimReply::error("invalid_input", "no active turn to steer"),
                    }
                }
                Some(_) => {
                    SimReply::error("thread_ownership", "thread is owned by a different session")
                }
                None => SimReply::error("invalid_input", "turn/steer needs threadId"),
            },
            "thread/unsubscribe" => SimReply::ok(json!({"status":"unsubscribed"})),
            _ => {
                let message = format!("unsupported method {method}");
                SimReply::error("unsupported", &message)
            }
        };
        send_reply(&mut socket, id, reply).await?;
    }
    Ok(())
}

/// Rehearse initialize, ownership, steer, notifications and two-session isolation.
///
/// # Errors
/// Reports a failed simulated handshake, ownership rejection or cleanup timeout.
#[allow(clippy::too_many_lines)] // One ordered two-session rehearsal keeps cleanup auditable.
pub async fn run_probe() -> Result<SimulationReport, String> {
    let ownership: Ownership = Arc::new(Mutex::new(HashMap::new()));
    let sequence = Arc::new(AtomicU64::new(1));
    let mut servers = JoinSet::new();
    let (transport_a, peer_a) = tokio::io::duplex(128 * 1024);
    let (transport_b, peer_b) = tokio::io::duplex(128 * 1024);
    servers.spawn(simulate_server(
        peer_a,
        0,
        ownership.clone(),
        sequence.clone(),
    ));
    servers.spawn(simulate_server(peer_b, 1, ownership.clone(), sequence));
    let client_a =
        Client::connect_with_approvals(transport_a, CancellationToken::new(), None).await;
    let client_a = match client_a {
        Ok(client) => client,
        Err(error) => {
            servers.abort_all();
            return Err(error);
        }
    };
    let client_b =
        Client::connect_with_approvals(transport_b, CancellationToken::new(), None).await;
    let client_b = match client_b {
        Ok(client) => client,
        Err(error) => {
            client_a.shutdown().await;
            servers.abort_all();
            return Err(error);
        }
    };

    let outcome: Result<SimulationReport, String> = async {
        let started = client_a
            .call(
                "thread/start",
                json!({"cwd": ".", "sandbox": "read-only", "ephemeral": true}),
            )
            .await?;
        let thread_a = started["thread"]["id"]
            .as_str()
            .ok_or("simulated thread/start returned no thread id")?
            .to_owned();
        let mut subscription_a = client_a.subscribe(&thread_a)?;
        let turn = client_a
            .call(
                "turn/start",
                json!({
                    "threadId": thread_a,
                    "input": [{"type": "text", "text": "synthetic request"}]
                }),
            )
            .await?;
        let turn_a = turn["turn"]["id"]
            .as_str()
            .ok_or("simulated turn/start returned no turn id")?
            .to_owned();
        let steer = client_a
            .call(
                "turn/steer",
                json!({
                    "threadId": thread_a,
                    "turnId": turn_a,
                    "input": [{"type": "text", "text": "synthetic steer"}]
                }),
            )
            .await?;
        let steer_supported = steer["turnId"].as_str() == Some(turn_a.as_str());
        let mut notifications_delivered = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), async {
            while let Some((_, frame)) = subscription_a.next_ordered().await {
                let Some(method) = frame.get("method").and_then(Value::as_str) else {
                    continue;
                };
                notifications_delivered.push(method.to_owned());
                if method == "turn/completed" {
                    break;
                }
            }
        })
        .await
        .map_err(|_| "simulated notifications timed out".to_owned())?;

        let foreign_steer = client_b
            .call(
                "turn/steer",
                json!({"threadId": thread_a, "input": [{"type": "text", "text": "foreign"}]}),
            )
            .await;
        let foreign_rejected = foreign_steer.is_err();
        let foreign_rejection_message = foreign_steer.err();
        let foreign_start = client_b
            .call(
                "turn/start",
                json!({
                    "threadId": thread_a,
                    "input": [{"type": "text", "text": "foreign"}]
                }),
            )
            .await;
        let foreign_rejected = foreign_rejected && foreign_start.is_err();

        let mut subscription_b = client_b.subscribe(&thread_a)?;
        let cross =
            tokio::time::timeout(Duration::from_millis(100), subscription_b.next_ordered()).await;
        let cross_session_notifications = usize::from(matches!(cross, Ok(Some(_))));
        drop(subscription_b);
        drop(subscription_a);
        let session_isolation = foreign_rejected && cross_session_notifications == 0;
        Ok(SimulationReport {
            initialized: true,
            server_version: "codex/0.167.0-simulated".into(),
            thread_ownership_enforced: foreign_rejected,
            foreign_session_rejected: foreign_rejected,
            foreign_rejection_message,
            steer_supported,
            notifications_delivered,
            cross_session_notifications,
            session_isolation,
            private_server: true,
            auto_connect_discovered_sockets: false,
        })
    }
    .await;

    client_a.shutdown().await;
    client_b.shutdown().await;
    let cleanup = tokio::time::timeout(Duration::from_secs(2), async {
        while let Some(joined) = servers.join_next().await {
            if let Ok(Err(error)) = joined {
                return Err(error);
            }
        }
        Ok(())
    })
    .await;
    match cleanup {
        Ok(Err(error)) if outcome.is_ok() => return Err(error),
        Err(_) => {
            servers.abort_all();
            if outcome.is_ok() {
                return Err("simulated app-server sessions did not stop".into());
            }
        }
        Ok(_) => {}
    }
    outcome
}
