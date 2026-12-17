use serde_json::{Map, Value, json};
use std::{
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};
use subtle::ConstantTimeEq;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::Semaphore,
    task::JoinSet,
    time,
};
use tokio_util::sync::CancellationToken;
use wf_core::{BackendFuture, ControlCommand};
use wf_store::RunDir;
use wf_tui::EventReader;

const PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/ui/index.html"
));
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const HEADER_LIMIT: usize = 8 * 1024;
const BODY_LIMIT: usize = 64 * 1024;
const RESULT_LIMIT: u64 = 2 * 1024 * 1024;
const BATCH_SIZE: usize = 32;
const CONNECTION_LIMIT: usize = 32;
const STREAM_LIMIT: usize = 16;

const SECURITY: &str = concat!(
    "Cache-Control: no-store\r\n",
    "Referrer-Policy: no-referrer\r\n",
    "X-Content-Type-Options: nosniff\r\n",
    "X-Frame-Options: DENY\r\n",
    "Content-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; ",
    "style-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; ",
    "base-uri 'none'; form-action 'none'\r\n",
);
const TOKEN_HEADER: &str = "x-codex-wf-token";
const OK: &str = "200 OK";
const BAD_REQUEST: &str = "400 Bad Request";
const UNAUTHORIZED: &str = "401 Unauthorized";
const FORBIDDEN: &str = "403 Forbidden";

pub(crate) trait Controls: Send + Sync {
    fn send(&self, command: ControlCommand) -> BackendFuture<'_, Result<Value, String>>;
}

impl Controls for RunDir {
    fn send(&self, command: ControlCommand) -> BackendFuture<'_, Result<Value, String>> {
        Box::pin(async move { crate::control::send(self, &command).await })
    }
}

struct Dashboard {
    address: SocketAddr,
    token: String,
    dir: RunDir,
    controls: Arc<dyn Controls>,
    streams: Semaphore,
}

async fn bind(port: u16) -> io::Result<TcpListener> {
    TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await
}

#[cfg(test)]
async fn accept_with_retry<T>(mut accept: impl AsyncFnMut() -> io::Result<T>) -> io::Result<T> {
    loop {
        match accept().await {
            Err(error) if crate::control::transient_accept(&error) => {
                time::sleep(Duration::from_millis(25)).await;
            }
            outcome => return outcome,
        }
    }
}

fn new_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

async fn serve_listener(
    listener: TcpListener,
    dashboard: Arc<Dashboard>,
    stop: CancellationToken,
    shutdown: impl Future<Output = io::Result<()>>,
) -> Result<(), String> {
    let mut clients = JoinSet::new();
    let signal = shutdown;
    tokio::pin!(signal);
    let result = loop {
        tokio::select! {
            outcome = &mut signal => break outcome,
            () = stop.cancelled() => break Ok(()),
            Some(_) = clients.join_next(), if !clients.is_empty() => {}
            incoming = async {
                loop {
                    match listener.accept().await {
                        Err(error) if crate::control::transient_accept(&error) => {
                            time::sleep(Duration::from_millis(25)).await;
                        }
                        outcome => return outcome,
                    }
                }
            }, if clients.len() < CONNECTION_LIMIT => {
                match incoming {
                    Ok((stream, peer)) if peer.ip().is_loopback() => {
                        let dashboard = Arc::clone(&dashboard);
                        let connection_stop = stop.clone();
                        clients.spawn(async move { connection(stream, &dashboard, connection_stop).await });
                    }
                    Ok(_) => {}
                    Err(error) => break Err(error),
                }
            }
        }
    };
    drop(listener);
    stop.cancel();
    let _ = time::timeout(3 * IO_TIMEOUT, async {
        while clients.join_next().await.is_some() {}
    })
    .await;
    result.map_err(|e| e.to_string())
}

pub(crate) async fn run(root: &Path, id: Option<&str>, port: u16) -> Result<(), String> {
    let dir = super::select_run(root, id)?;
    let listener = bind(port).await.map_err(|e| e.to_string())?;
    let address = listener.local_addr().map_err(|e| e.to_string())?;
    let token = new_token();
    println!("Workflow dashboard: http://{address}/?token={token}");
    let dashboard = Arc::new(Dashboard {
        address,
        token,
        controls: Arc::new(dir.clone()),
        streams: Semaphore::new(STREAM_LIMIT),
        dir,
    });
    let stop = CancellationToken::new();
    serve_listener(listener, dashboard, stop, tokio::signal::ctrl_c()).await
}

pub(crate) struct RunningUi {
    pub(crate) address: SocketAddr,
    pub(crate) token: String,
    stop: CancellationToken,
    task: Option<tokio::task::JoinHandle<Result<(), String>>>,
}

impl RunningUi {
    #[must_use]
    pub(crate) fn model_url(&self) -> String {
        format!("http://{}/", self.address)
    }

    pub(crate) async fn shutdown(mut self) -> Result<(), String> {
        self.stop.cancel();
        let Some(task) = self.task.take() else {
            return Ok(());
        };
        match time::timeout(3 * IO_TIMEOUT, task).await {
            Ok(Ok(result)) => result,
            Ok(Err(error)) => Err(error.to_string()),
            Err(_) => Err("dashboard server did not stop in time".into()),
        }
    }
}

impl Drop for RunningUi {
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

pub(crate) async fn start_probe(
    root: &Path,
    id: &str,
    controls: Arc<dyn Controls>,
) -> Result<RunningUi, String> {
    let dir = super::select_run(root, Some(id))?;
    let listener = bind(0).await.map_err(|e| e.to_string())?;
    let address = listener.local_addr().map_err(|e| e.to_string())?;
    let token = new_token();
    let dashboard = Arc::new(Dashboard {
        address,
        token: token.clone(),
        controls,
        streams: Semaphore::new(STREAM_LIMIT),
        dir,
    });
    let stop = CancellationToken::new();
    let server_stop = stop.clone();
    let task = tokio::spawn(async move {
        serve_listener(
            listener,
            dashboard,
            server_stop,
            std::future::pending::<io::Result<()>>(),
        )
        .await
    });
    Ok(RunningUi {
        address,
        token,
        stop,
        task: Some(task),
    })
}

enum Route {
    Page,
    Events,
    Result,
    Summary,
    Checkpoints,
    CheckpointPreview(String),
    CheckpointCompare(String),
    Control(usize),
}

fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(name, _)| *name == key)
        .map(|(_, value)| value)
}

fn valid_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'))
}

fn token_matches(received: Option<&[u8]>, token: &str) -> bool {
    received.is_some_and(|received| bool::from(received.ct_eq(token.as_bytes())))
}

fn route(head: &[u8], dashboard: &Dashboard) -> Result<Route, &'static str> {
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut request = httparse::Request::new(&mut headers);
    if !request.parse(head).is_ok_and(|parsed| parsed.is_complete()) || request.version != Some(1) {
        return Err(BAD_REQUEST);
    }
    let unique = |name: &str| {
        let mut values = request
            .headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case(name));
        let value = values.next().map(|header| header.value);
        if values.next().is_some() {
            Err(BAD_REQUEST)
        } else {
            Ok(value)
        }
    };
    let host = dashboard.address.to_string();
    if unique("host")? != Some(host.as_bytes()) {
        return Err(FORBIDDEN);
    }
    if unique("transfer-encoding")?.is_some() {
        return Err(BAD_REQUEST);
    }
    let header_token = unique(TOKEN_HEADER)?;
    let length = unique("content-length")?.map_or(Ok(0), |raw| {
        std::str::from_utf8(raw)
            .ok()
            .filter(|text| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|text| text.parse::<usize>().ok())
            .ok_or(BAD_REQUEST)
    })?;
    let target = request.path.ok_or(BAD_REQUEST)?;
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    match request.method {
        Some("GET") if length == 0 => {
            let token = query_param(query, "token").map(str::as_bytes);
            if !token_matches(header_token.or(token), &dashboard.token) {
                return Err(UNAUTHORIZED);
            }
            match path {
                "/" => Ok(Route::Page),
                "/events" => Ok(Route::Events),
                "/result" => Ok(Route::Result),
                "/summary" => Ok(Route::Summary),
                "/checkpoints" => Ok(Route::Checkpoints),
                "/checkpoints/preview" => query_param(query, "id")
                    .or_else(|| query_param(query, "checkpointId"))
                    .or_else(|| query_param(query, "checkpoint"))
                    .filter(|id| valid_identifier(id))
                    .map(|id| Route::CheckpointPreview(id.to_owned()))
                    .ok_or(BAD_REQUEST),
                "/checkpoints/compare" => query_param(query, "otherRunId")
                    .or_else(|| query_param(query, "other"))
                    .filter(|id| valid_identifier(id))
                    .map(|id| Route::CheckpointCompare(id.to_owned()))
                    .ok_or(BAD_REQUEST),
                _ => Err("404 Not Found"),
            }
        }
        Some("POST") if target == "/control" => {
            let origin = format!("http://{host}");
            if unique("origin")? != Some(origin.as_bytes()) {
                return Err(FORBIDDEN);
            }
            if !token_matches(header_token, &dashboard.token) {
                return Err(UNAUTHORIZED);
            }
            if length == 0 {
                return Err("411 Length Required");
            }
            if length > BODY_LIMIT {
                return Err("413 Content Too Large");
            }
            Ok(Route::Control(length))
        }
        _ => Err("405 Method Not Allowed"),
    }
}

async fn timed<T>(operation: impl Future<Output = io::Result<T>>) -> io::Result<T> {
    time::timeout(IO_TIMEOUT, operation)
        .await
        .map_err(io::Error::from)?
}

async fn reply(
    mut output: impl AsyncWrite + Unpin,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> io::Result<()> {
    timed(async {
        let head = format!(
            "HTTP/1.1 {status}\r\n{SECURITY}Connection: close\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        output.write_all(head.as_bytes()).await?;
        output.write_all(body).await?;
        output.shutdown().await
    }).await
}

async fn connection(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send,
    dashboard: &Dashboard,
    stop: CancellationToken,
) -> io::Result<()> {
    let mut stream = BufReader::new(stream);
    let head = timed(async {
        let mut head = Vec::new();
        while head.len() < HEADER_LIMIT && !head.ends_with(b"\r\n\r\n") {
            head.push(stream.read_u8().await?);
        }
        Ok(head)
    })
    .await?;
    let route = if head.ends_with(b"\r\n\r\n") {
        route(&head, dashboard)
    } else {
        Err("431 Request Header Fields Too Large")
    };
    match route {
        Ok(Route::Page) => reply(stream, OK, "text/html; charset=utf-8", PAGE.as_bytes()).await,
        Ok(Route::Events) => match dashboard.streams.try_acquire() {
            Ok(_permit) => events(stream, dashboard, stop).await,
            Err(_) => {
                reply(
                    stream,
                    "503 Service Unavailable",
                    "text/plain; charset=utf-8",
                    b"All dashboard event slots are occupied",
                )
                .await
            }
        },
        Ok(Route::Result) => result(stream, &dashboard.dir).await,
        Ok(Route::Summary) => summary(stream, &dashboard.dir).await,
        Ok(Route::Checkpoints) => checkpoints(stream, &dashboard.dir).await,
        Ok(Route::CheckpointPreview(id)) => checkpoint_preview(stream, &dashboard.dir, id).await,
        Ok(Route::CheckpointCompare(other)) => {
            checkpoint_compare(stream, &dashboard.dir, other).await
        }
        Ok(Route::Control(length)) => control(stream, dashboard, length).await,
        Err(status) => {
            reply(
                stream,
                status,
                "text/plain; charset=utf-8",
                status.as_bytes(),
            )
            .await
        }
    }
}

async fn result(output: impl AsyncWrite + Unpin, dir: &RunDir) -> io::Result<()> {
    let current = state(dir.clone()).await?;
    if !current.terminal() || current.status == "interrupted" {
        return reply(
            output,
            "404 Not Found",
            "application/json",
            br#"{"error":"No saved result for the current attempt"}"#,
        )
        .await;
    }
    let path = dir.result_path();
    let (status, body) = match tokio::fs::symlink_metadata(&path).await {
        Ok(metadata) if metadata.is_file() => {
            if metadata.len() > RESULT_LIMIT {
                return result_too_large(output).await;
            }
            let mut bytes = Vec::new();
            timed(async {
                tokio::fs::File::open(&path)
                    .await?
                    .take(RESULT_LIMIT + 1)
                    .read_to_end(&mut bytes)
                    .await
            })
            .await?;
            if bytes.len() as u64 > RESULT_LIMIT {
                return result_too_large(output).await;
            }
            (OK, bytes)
        }
        Ok(_) => ("404 Not Found", br#"{"error":"No saved result"}"#.to_vec()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            ("404 Not Found", br#"{"error":"No saved result"}"#.to_vec())
        }
        Err(error) => return Err(error),
    };
    reply(output, status, "application/json", &body).await
}

async fn result_too_large(output: impl AsyncWrite + Unpin) -> io::Result<()> {
    reply(output, "413 Content Too Large", "application/json",
        br#"{"error":"Saved result exceeds 2 MiB. Open result.json in the run directory.","tooLarge":true}"#).await
}

async fn summary(output: impl AsyncWrite + Unpin, dir: &RunDir) -> io::Result<()> {
    let dir = dir.clone();
    let built = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let state = crate::runner::status(&dir)?;
        let summary = wf_store::summary::build(&dir, &state.status)?;
        let cursor = wf_store::summary::current_cursor(&dir)?;
        let team = crate::commands::team::latest_board(&dir)?;
        let run_id = summary.run_id.clone();
        Ok(json!({
            "runId": run_id,
            "status": state.status,
            "paused": state.paused,
            "summary": summary,
            "cursor": cursor,
            "team": team,
        }))
    })
    .await
    .map_err(io::Error::other)?;
    match built {
        Ok(value) => {
            let body = serde_json::to_vec(&value).map_err(io::Error::other)?;
            reply(output, OK, "application/json", &body).await
        }
        Err(error) => {
            let body = serde_json::to_vec(&json!({"error": error})).map_err(io::Error::other)?;
            reply(output, "409 Conflict", "application/json", &body).await
        }
    }
}

fn root_of(dir: &RunDir) -> Result<PathBuf, String> {
    dir.path()
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| "run directory has no state root".to_owned())
}

fn denied_checkpoint_key(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "before"
            | "after"
            | "preimage"
            | "postimage"
            | "pre"
            | "post"
            | "old"
            | "new"
            | "original"
            | "current"
            | "content"
            | "contents"
            | "bytes"
            | "data"
            | "body"
            | "text"
            | "prompt"
            | "prompts"
            | "message"
            | "messages"
            | "result"
            | "secret"
            | "secrets"
            | "password"
            | "token"
            | "credential"
            | "credentials"
            | "authorization"
            | "cookie"
            | "env"
            | "raw"
    )
}

fn truncate_projected(text: &str, limit: usize) -> String {
    let end = text.floor_char_boundary(text.len().min(limit));
    text[..end].to_owned()
}

fn safe_relative_path(path: &str) -> bool {
    path.starts_with("worktrees/")
        && !path.contains('\\')
        && !path.contains('\0')
        && path
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

fn absolute_path_like(text: &str) -> bool {
    let bytes = text.as_bytes();
    text.starts_with('/')
        || text.starts_with("\\\\")
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/'))
}

fn project_string(text: &str) -> Value {
    if absolute_path_like(text) {
        Value::String("[redacted-path]".into())
    } else {
        Value::String(truncate_projected(text, 512))
    }
}

fn project_value(value: &Value, depth: usize) -> Value {
    if depth > 8 {
        return Value::Null;
    }
    match value {
        Value::Object(map) => {
            let mut visible = Map::new();
            for (key, item) in map.iter().take(256) {
                if denied_checkpoint_key(key) {
                    continue;
                }
                if key == "path" && item.as_str().is_some_and(|path| !safe_relative_path(path)) {
                    continue;
                }
                if key == "paths" {
                    if let Some(items) = item.as_array() {
                        let kept: Vec<Value> = items
                            .iter()
                            .filter(|entry| entry.as_str().is_some_and(safe_relative_path))
                            .take(256)
                            .map(|entry| project_value(entry, depth + 1))
                            .collect();
                        visible.insert(key.clone(), Value::Array(kept));
                    }
                    continue;
                }
                visible.insert(key.clone(), project_value(item, depth + 1));
            }
            Value::Object(visible)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .take(256)
                .map(|item| project_value(item, depth + 1))
                .collect(),
        ),
        Value::String(text) => project_string(text),
        other => other.clone(),
    }
}

fn ensure_object(value: Value, key: &str) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        Value::Array(items) => {
            let mut map = Map::new();
            map.insert(key.into(), Value::Array(items));
            map
        }
        other => {
            let mut map = Map::new();
            map.insert(key.into(), other);
            map
        }
    }
}

async fn checkpoint_reply(
    output: impl AsyncWrite + Unpin,
    built: Result<Value, String>,
) -> io::Result<()> {
    match built {
        Ok(value) => {
            let body = serde_json::to_vec(&value).map_err(io::Error::other)?;
            reply(output, OK, "application/json", &body).await
        }
        Err(error) => {
            let body = serde_json::to_vec(&json!({"error": error})).map_err(io::Error::other)?;
            reply(output, "409 Conflict", "application/json", &body).await
        }
    }
}

async fn checkpoints(output: impl AsyncWrite + Unpin, dir: &RunDir) -> io::Result<()> {
    let dir = dir.clone();
    let built = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let run_id = crate::commands::run_id(&dir)?;
        let root = root_of(&dir)?;
        let value = crate::commands::checkpoint::dispatch(
            &root,
            &json!({"op":"list","runId":run_id.clone()}),
            crate::commands::checkpoint::CLI_OWNER,
        )?;
        let mut object = ensure_object(project_value(&value, 0), "checkpoints");
        if !object.contains_key("checkpoints")
            && let Some(items) = object.get("items").cloned()
        {
            object.insert("checkpoints".into(), items);
        }
        object.insert("runId".into(), json!(run_id.clone()));
        object.insert("readOnly".into(), json!(true));
        object.insert("restoreVia".into(), json!("cli"));
        object.insert(
            "fallback".into(),
            crate::commands::checkpoint::fallback_commands(&run_id, None, None),
        );
        Ok(Value::Object(object))
    })
    .await
    .map_err(io::Error::other)?;
    checkpoint_reply(output, built).await
}

async fn checkpoint_preview(
    output: impl AsyncWrite + Unpin,
    dir: &RunDir,
    checkpoint_id: String,
) -> io::Result<()> {
    let dir = dir.clone();
    let built = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let run_id = crate::commands::run_id(&dir)?;
        let root = root_of(&dir)?;
        let value = crate::commands::checkpoint::dispatch(
            &root,
            &json!({
                "op":"preview",
                "runId":run_id.clone(),
                "checkpointId":checkpoint_id.clone(),
            }),
            crate::commands::checkpoint::CLI_OWNER,
        )?;
        let mut object = ensure_object(project_value(&value, 0), "preview");
        let preview_hash = object
            .get("previewHash")
            .and_then(Value::as_str)
            .map(str::to_owned);
        object.insert("runId".into(), json!(run_id.clone()));
        object.insert("checkpointId".into(), json!(checkpoint_id.clone()));
        object.insert("readOnly".into(), json!(true));
        object.insert("restoreVia".into(), json!("cli"));
        object.insert(
            "fallback".into(),
            crate::commands::checkpoint::fallback_commands(
                &run_id,
                Some(&checkpoint_id),
                preview_hash.as_deref(),
            ),
        );
        Ok(Value::Object(object))
    })
    .await
    .map_err(io::Error::other)?;
    checkpoint_reply(output, built).await
}

async fn checkpoint_compare(
    output: impl AsyncWrite + Unpin,
    dir: &RunDir,
    other_run_id: String,
) -> io::Result<()> {
    let dir = dir.clone();
    let built = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let run_id = crate::commands::run_id(&dir)?;
        let root = root_of(&dir)?;
        let value = crate::commands::checkpoint::dispatch(
            &root,
            &json!({
                "op":"compare",
                "runId":run_id.clone(),
                "otherRunId":other_run_id.clone(),
            }),
            crate::commands::checkpoint::CLI_OWNER,
        )?;
        let mut object = ensure_object(project_value(&value, 0), "comparison");
        let mut fallback = crate::commands::checkpoint::fallback_commands(&run_id, None, None);
        if let Some(entry) = fallback.as_object_mut() {
            entry.insert(
                "compare".into(),
                json!(format!("codex-wf compare-runs {run_id} {other_run_id}")),
            );
        }
        object.insert("readOnly".into(), json!(true));
        object.insert("fallback".into(), fallback);
        Ok(Value::Object(object))
    })
    .await
    .map_err(io::Error::other)?;
    checkpoint_reply(output, built).await
}

async fn control(
    mut stream: impl AsyncRead + AsyncWrite + Unpin,
    dashboard: &Dashboard,
    length: usize,
) -> io::Result<()> {
    let mut bytes = vec![0; length];
    timed(stream.read_exact(&mut bytes)).await?;
    let (status, response) = match serde_json::from_slice::<ControlCommand>(&bytes) {
        Ok(
            command @ (ControlCommand::Pause
            | ControlCommand::Continue
            | ControlCommand::Stop
            | ControlCommand::InspectAgent { .. }
            | ControlCommand::StopAgent { .. }
            | ControlCommand::RestartAgent { .. }
            | ControlCommand::SteerAgent { .. }),
        ) => match dashboard.controls.send(command).await {
            Ok(value) => (OK, value),
            Err(error) => ("409 Conflict", json!({"error": error})),
        },
        Ok(ControlCommand::RespondApproval { .. }) => (
            FORBIDDEN,
            json!({"error": "Approval responses are only available in the interactive owner"}),
        ),
        Ok(_) => (BAD_REQUEST, json!({"error": "Unsupported control request"})),
        Err(error) => (
            BAD_REQUEST,
            json!({"error": format!("Invalid control request: {error}")}),
        ),
    };
    let body = serde_json::to_vec(&response).map_err(io::Error::other)?;
    reply(stream, status, "application/json", &body).await
}

async fn events(
    stream: impl AsyncRead + AsyncWrite + Unpin,
    dashboard: &Dashboard,
    stop: CancellationToken,
) -> io::Result<()> {
    let (mut input, mut output) = tokio::io::split(stream);
    let head = format!(
        "HTTP/1.1 {OK}\r\n{SECURITY}Connection: close\r\nContent-Type: text/event-stream\r\n\r\n"
    );
    timed(output.write_all(head.as_bytes())).await?;
    let buffer = EventReader::open(dashboard.dir.events_path());
    tokio::select! {
        () = stop.cancelled() => Ok(()),
        _ = input.read_u8() => Ok(()),
        result = stream_events(&mut output, buffer, dashboard.dir.clone()) => result,
    }
}

#[derive(PartialEq, Eq)]
struct DashboardState {
    status: String,
    updated_at: Option<SystemTime>,
}

impl DashboardState {
    fn terminal(&self) -> bool {
        matches!(
            self.status.as_str(),
            "completed" | "failed" | "stopped" | "interrupted"
        )
    }
}

async fn state(dir: RunDir) -> io::Result<DashboardState> {
    let state = tokio::task::spawn_blocking(move || crate::runner::status(&dir))
        .await
        .map_err(io::Error::other)?
        .map_err(io::Error::other)?;
    Ok(DashboardState {
        status: state.status,
        updated_at: state.updated_at,
    })
}

async fn stream_events(
    mut output: impl AsyncWrite + Unpin,
    mut reader: EventReader,
    dir: RunDir,
) -> io::Result<()> {
    let mut initial = true;
    let mut previous: Option<DashboardState> = None;
    let mut latest = state(dir.clone()).await?;
    let mut last_sent = time::Instant::now();
    loop {
        if !latest.terminal() || previous.as_ref() != Some(&latest) {
            let (next, caught_up) = send_batch(&mut output, reader).await?;
            reader = next;
            if !caught_up {
                time::sleep(Duration::from_millis(1)).await;
                continue;
            }
        }
        if initial {
            timed(output.write_all(b"event: ready\ndata: {}\n\n")).await?;
            initial = false;
        }
        if previous.as_ref() != Some(&latest) {
            let message = json!({"status": latest.status});
            let data = format!("event: status\ndata: {message}\n\n");
            timed(output.write_all(data.as_bytes())).await?;
        }
        let delay = if latest.terminal() {
            Duration::from_secs(2)
        } else {
            Duration::from_millis(250)
        };
        previous = Some(latest);
        time::sleep(delay).await;
        latest = state(dir.clone()).await?;
        if last_sent.elapsed() >= Duration::from_secs(2) {
            timed(output.write_all(b": keepalive\n\n")).await?;
            last_sent = time::Instant::now();
        }
    }
}

async fn send_batch(
    output: &mut (impl AsyncWrite + Unpin),
    mut reader: EventReader,
) -> io::Result<(EventReader, bool)> {
    let (reader, batch) = tokio::task::spawn_blocking(move || {
        let batch = reader.poll_observed_batch(BATCH_SIZE);
        (reader, batch)
    })
    .await
    .map_err(io::Error::other)?;
    let batch = match batch {
        Ok(batch) => batch,
        Err(error) => {
            let message = json!({"message": error.to_string()});
            let data = format!("event: read-error\ndata: {message}\n\n");
            timed(output.write_all(data.as_bytes())).await?;
            return Err(io::Error::other(error));
        }
    };
    let caught_up = batch.len() < BATCH_SIZE;
    for record in batch {
        let event = serde_json::to_string(&record.event).map_err(io::Error::other)?;
        let data = format!("event: run\ndata: {event}\n\n");
        timed(output.write_all(data.as_bytes())).await?;
    }
    Ok((reader, caught_up))
}

#[cfg(test)]
mod tests;
