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
        SessionRequest::State { home, socket, .. } | SessionRequest::Queue { home, socket, .. } => {
            (home, socket)
        }
    };
    if !home.is_absolute()
        || !socket.is_absolute()
        || !socket.try_exists().map_err(|e| e.to_string())?
    {
        return Err("dedicated session socket unavailable; no daemon will be started".into());
    }
    let (mut child, io) = spawn_proxy(backend, socket, Some(home))?;
    let stderr = child
        .child
        .stderr()
        .take()
        .ok_or("session proxy stderr unavailable")?;
    let mut stderr = tokio::spawn(process::stderr_tail(stderr, None));
    let result = tokio::time::timeout(Duration::from_secs(12), exchange(io, &request))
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
    result
        .and_then(|result| cleanup.map(|()| result).map_err(|error| error.to_string()))
        .map_err(|error| {
            if errors.is_empty() {
                error
            } else {
                format!(
                    "{error}; session proxy stderr: {}",
                    String::from_utf8_lossy(&errors)
                )
            }
        })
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
) -> Result<SessionResponse, String> {
    let mut ws = connect(io).await?;
    let result = exchange_connected(&mut ws, request).await;
    let _ = ws.close(None).await;
    result
}

pub(crate) async fn connect<S: AsyncRead + AsyncWrite + Unpin>(
    io: S,
) -> Result<WebSocketStream<S>, String> {
    let config = WebSocketConfig::default()
        .read_buffer_size(4096)
        .write_buffer_size(0)
        .max_write_buffer_size(2 * 1024 * 1024)
        .max_frame_size(Some(1024 * 1024))
        .max_message_size(Some(1024 * 1024));
    client_async_with_config("ws://localhost/", io, Some(config))
        .await
        .map(|(ws, _)| ws)
        .map_err(|e| e.to_string())
}

async fn exchange_connected<S: AsyncRead + AsyncWrite + Unpin>(
    ws: &mut WebSocketStream<S>,
    request: &SessionRequest,
) -> Result<SessionResponse, String> {
    send(ws,json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"codex-wf","title":"codex-wf session delivery","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}}})).await?;
    response(ws, 1).await?;
    send(ws, json!({"method":"initialized","params":{}})).await?;
    let (method, params) = match request {
        SessionRequest::State { thread_id, .. } => (
            "thread/read",
            json!({"threadId":thread_id,"includeTurns":false}),
        ),
        SessionRequest::Queue {
            thread_id, message, ..
        } => {
            if message.len() > 64 * 1024 {
                return Err("queue message exceeds 64 KiB".into());
            }
            (
                "thread/queue/add",
                json!({"threadId":thread_id,"clientUserMessageId":uuid::Uuid::new_v4().to_string(),"input":[{"type":"text","text":message}]}),
            )
        }
    };
    send(ws, json!({"id":2,"method":method,"params":params})).await?;
    let value = response(ws, 2).await?;
    match request {
        SessionRequest::Queue { .. } => Ok(SessionResponse::Queued),
        SessionRequest::State { thread_id, .. } => {
            if value["thread"]["id"].as_str() != Some(thread_id.as_str()) {
                return Err("session RPC returned a different thread".into());
            }
            let state = match value["thread"]["status"]["type"].as_str() {
                Some("idle") => SessionStatus::Idle,
                Some("active") => SessionStatus::Busy,
                Some("notLoaded") => SessionStatus::Closed,
                _ => return Err("unknown or unhealthy session status; delivery refused".into()),
            };
            Ok(SessionResponse::State(state))
        }
    }
}
