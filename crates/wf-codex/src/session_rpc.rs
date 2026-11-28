//! WebSocket JSON-RPC through Codex's local byte proxy, never thread/resume.
use crate::{CodexBackend, process};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    pin::Pin,
    process::Stdio,
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    process::{ChildStdin, ChildStdout},
};
use tokio_tungstenite::{
    WebSocketStream, client_async_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};
use wf_core::{SessionRequest, SessionResponse, SessionStatus};

#[derive(Debug)]
pub(crate) struct ProxyIo {
    reader: ChildStdout,
    writer: ChildStdin,
}
impl AsyncRead for ProxyIo {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().reader).poll_read(cx, buf)
    }
}
impl AsyncWrite for ProxyIo {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.get_mut().writer).poll_write(cx, buf)
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().writer).poll_flush(cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().writer).poll_shutdown(cx)
    }
}
pub(crate) async fn execute(
    backend: &CodexBackend,
    request: SessionRequest,
) -> Result<SessionResponse, String> {
    let (home, socket) = match &request {
        SessionRequest::State { home, socket, .. }
        | SessionRequest::Queue { home, socket, .. }
        | SessionRequest::DeliverIfIdle { home, socket, .. } => (home, socket),
    };
    if !home.is_absolute() || !socket.is_absolute() {
        return Err("dedicated session home and socket must be absolute".into());
    }
    let combined = matches!(request, SessionRequest::DeliverIfIdle { .. });
    let available = match socket.try_exists() {
        Ok(true) => Ok(()),
        Ok(false) => {
            Err("dedicated session socket unavailable; no daemon will be started".to_owned())
        }
        Err(error) => Err(error.to_string()),
    };
    if let Err(error) = available {
        return if combined {
            Ok(SessionResponse::ReadUnavailable(error))
        } else {
            Err(error)
        };
    }
    let (mut child, io) = match spawn_proxy(backend, socket, Some(home)) {
        Ok(transport) => transport,
        Err(error) if combined => return Ok(SessionResponse::ReadUnavailable(error)),
        Err(error) => return Err(error),
    };
    let stderr = child
        .child
        .stderr()
        .take()
        .ok_or("session proxy stderr unavailable")?;
    let mut stderr = tokio::spawn(process::stderr_tail(stderr, None));
    let mut queue_started = false;
    let result = tokio::time::timeout(
        Duration::from_secs(12),
        exchange(io, &request, &mut queue_started),
    )
    .await
    .map_err(|_| "session proxy timed out after 12 seconds".to_string())
    .and_then(|result| result);
    let cleanup = child.terminate_and_reap(Duration::from_millis(150)).await;
    let errors = if let Ok(Ok(Ok(bytes))) =
        tokio::time::timeout(Duration::from_millis(250), &mut stderr).await
    {
        bytes
    } else {
        stderr.abort();
        Vec::new()
    };
    let result = with_proxy_cleanup(result, cleanup).map_err(|error| {
        if errors.is_empty() {
            error
        } else {
            format!(
                "{error}; session proxy stderr: {}",
                String::from_utf8_lossy(&errors)
            )
        }
    });
    match result {
        Err(error) if combined && !queue_started => Ok(SessionResponse::ReadUnavailable(error)),
        result => result,
    }
}

fn with_proxy_cleanup(
    result: Result<SessionResponse, String>,
    cleanup: std::io::Result<()>,
) -> Result<SessionResponse, String> {
    if matches!(result, Ok(SessionResponse::Delivered)) {
        if let Err(error) = cleanup {
            eprintln!("session proxy cleanup after delivery: {error}");
        }
        return result;
    }
    result.and_then(|result| cleanup.map(|()| result).map_err(|error| error.to_string()))
}

#[cfg(test)]
#[test]
fn session_rpc_preserves_delivered_outcome_when_proxy_cleanup_errors() {
    let result = with_proxy_cleanup(
        Ok(SessionResponse::Delivered),
        Err(std::io::Error::other("fixture cleanup failure")),
    );
    assert_eq!(result.unwrap(), SessionResponse::Delivered);
}
pub(crate) fn spawn_proxy(
    backend: &CodexBackend,
    socket: &std::path::Path,
    home: Option<&std::path::Path>,
) -> Result<(process::ProcessTree, ProxyIo), String> {
    let mut command = tokio::process::Command::new(&backend.program);
    command
        .args(["app-server", "proxy", "--sock"])
        .arg(socket)
        .current_dir(&backend.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(home) = home {
        command.env("CODEX_HOME", home).current_dir(home);
    } else if std::env::var_os("CODEX_HOME").is_some_and(|home| home.is_empty()) {
        command.env_remove("CODEX_HOME");
    }
    let mut child = process::spawn_command(command).map_err(|e| e.to_string())?;
    let io = ProxyIo {
        reader: child
            .child
            .stdout()
            .take()
            .ok_or("session proxy stdout unavailable")?,
        writer: child
            .child
            .stdin()
            .take()
            .ok_or("session proxy stdin unavailable")?,
    };
    Ok((child, io))
}
async fn send<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
    value: Value,
) -> Result<(), String> {
    socket
        .send(Message::Text(value.to_string().into()))
        .await
        .map_err(|e| e.to_string())
}
async fn response<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
    id: u64,
) -> Result<Value, String> {
    for _ in 0..10_000 {
        let message = socket
            .next()
            .await
            .ok_or("session proxy closed")?
            .map_err(|e| e.to_string())?;
        match message {
            Message::Text(text) => {
                let value: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
                if value.get("method").is_some()
                    || value.get("id").and_then(Value::as_u64) != Some(id)
                {
                    continue;
                }
                if let Some(error) = value.get("error") {
                    return Err(format!(
                        "Codex session RPC: {}",
                        error.get("message").unwrap_or(error)
                    ));
                }
                return value
                    .get("result")
                    .cloned()
                    .ok_or_else(|| "session RPC result missing".into());
            }
            Message::Ping(_) => socket.flush().await.map_err(|e| e.to_string())?,
            Message::Pong(_) => {}
            Message::Close(_) => return Err("session proxy closed before its response".into()),
            _ => return Err("unexpected session proxy frame".into()),
        }
    }
    Err("session RPC exceeded 10000 unrelated frames".into())
}
pub(crate) async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(
    io: S,
    request: &SessionRequest,
    queue_started: &mut bool,
) -> Result<SessionResponse, String> {
    let mut ws = connect(io).await?;
    let result = exchange_connected(&mut ws, request, queue_started).await;
    let _ = ws.close(None).await;
    result
}

pub(crate) async fn connect<S: AsyncRead + AsyncWrite + Unpin>(
    io: S,
) -> Result<WebSocketStream<S>, String> {
    connect_with_limit(io, 1024 * 1024).await
}

pub(crate) async fn connect_with_limit<S: AsyncRead + AsyncWrite + Unpin>(
    io: S,
    max_message: usize,
) -> Result<WebSocketStream<S>, String> {
    let config = WebSocketConfig::default()
        .read_buffer_size(4096)
        .write_buffer_size(0)
        .max_write_buffer_size(2 * max_message)
        .max_frame_size(Some(max_message))
        .max_message_size(Some(max_message));
    client_async_with_config("ws://localhost/", io, Some(config))
        .await
        .map(|(ws, _)| ws)
        .map_err(|e| e.to_string())
}

async fn exchange_connected<S: AsyncRead + AsyncWrite + Unpin>(
    ws: &mut WebSocketStream<S>,
    request: &SessionRequest,
    queue_started: &mut bool,
) -> Result<SessionResponse, String> {
    send(ws,json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"codex-wf","title":"codex-wf session delivery","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}}})).await?;
    response(ws, 1).await?;
    send(ws, json!({"method":"initialized","params":{}})).await?;
    match request {
        SessionRequest::State { thread_id, .. } => {
            read_thread(ws, thread_id).await.map(SessionResponse::State)
        }
        SessionRequest::Queue {
            thread_id, message, ..
        } => {
            queue(ws, 2, thread_id, message).await?;
            Ok(SessionResponse::Queued)
        }
        SessionRequest::DeliverIfIdle {
            thread_id,
            message,
            lease,
            ..
        } => {
            match read_thread(ws, thread_id).await? {
                SessionStatus::Busy => return Ok(SessionResponse::Busy),
                SessionStatus::Closed => return Ok(SessionResponse::Closed),
                SessionStatus::Idle => {}
            }
            if let Some(lease) = lease
                && !lease.is_held()?
            {
                return Ok(SessionResponse::Closed);
            }
            // Beyond this point a lost response may conceal an accepted enqueue.
            *queue_started = true;
            queue(ws, 3, thread_id, message).await?;
            Ok(SessionResponse::Delivered)
        }
    }
}

async fn read_thread<S: AsyncRead + AsyncWrite + Unpin>(
    ws: &mut WebSocketStream<S>,
    thread_id: &str,
) -> Result<SessionStatus, String> {
    send(
        ws,
        json!({"id":2,"method":"thread/read","params":{"threadId":thread_id,"includeTurns":false}}),
    )
    .await?;
    let value = response(ws, 2).await?;
    if value["thread"]["id"].as_str() != Some(thread_id) {
        return Err("session RPC returned a different thread".into());
    }
    match value["thread"]["status"]["type"].as_str() {
        Some("idle") => Ok(SessionStatus::Idle),
        Some("active") => Ok(SessionStatus::Busy),
        Some("notLoaded") => Ok(SessionStatus::Closed),
        _ => Err("unknown or unhealthy session status; delivery refused".into()),
    }
}

async fn queue<S: AsyncRead + AsyncWrite + Unpin>(
    ws: &mut WebSocketStream<S>,
    id: u64,
    thread_id: &str,
    message: &str,
) -> Result<(), String> {
    if message.len() > 64 * 1024 {
        return Err("queue message exceeds 64 KiB".into());
    }
    send(
        ws,
        json!({
            "id":id,
            "method":"thread/queue/add",
            "params": {
                "threadId":thread_id,
                "clientUserMessageId":uuid::Uuid::new_v4().to_string(),
                "input":[{"type":"text","text":message,"text_elements":[]}],
            },
        }),
    )
    .await?;
    response(ws, id).await.map(|_| ())
}
