use serde_json::{Value, json};
use std::{io, net::SocketAddr, path::Path, sync::Arc, time::Duration};
use subtle::ConstantTimeEq;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpListener,
    task::JoinSet,
    time::{self, MissedTickBehavior},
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
const BATCH_SIZE: usize = 32;
const CONNECTION_LIMIT: usize = 32;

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

trait Controls: Send + Sync {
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
}

async fn bind(port: u16) -> io::Result<TcpListener> {
    TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await
}

pub(crate) async fn run(root: &Path, id: Option<&str>, port: u16) -> Result<(), String> {
    let dir = super::select_run(root, id)?;
    let listener = bind(port).await.map_err(|e| e.to_string())?;
    let address = listener.local_addr().map_err(|e| e.to_string())?;
    let token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    println!("Workflow dashboard: http://{address}/?token={token}");
    let dashboard = Arc::new(Dashboard {
        address,
        token,
        controls: Arc::new(dir.clone()),
        dir,
    });
    let stop = CancellationToken::new();
    let mut clients = JoinSet::new();
    let signal = tokio::signal::ctrl_c();
    tokio::pin!(signal);
    let result = loop {
        tokio::select! {
            outcome = &mut signal => break outcome,
            Some(_) = clients.join_next(), if !clients.is_empty() => {}
            incoming = listener.accept(), if clients.len() < CONNECTION_LIMIT => {
                match incoming {
                    Ok((stream, peer)) if peer.ip().is_loopback() => {
                        let dashboard = Arc::clone(&dashboard);
                        let stop = stop.clone();
                        clients.spawn(async move { connection(stream, &dashboard, stop).await });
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

enum Route {
    Page,
    Events,
    Control(usize),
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
            let token = query.strip_prefix("token=").map(str::as_bytes);
            if !token_matches(header_token.or(token), &dashboard.token) {
                return Err(UNAUTHORIZED);
            }
            match path {
                "/" => Ok(Route::Page),
                "/events" => Ok(Route::Events),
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
        Ok(Route::Events) => events(stream, dashboard, stop).await,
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
            | ControlCommand::StopAgent { .. }
            | ControlCommand::RestartAgent { .. }
            | ControlCommand::RespondApproval { .. }),
        ) => match dashboard.controls.send(command).await {
            Ok(value) => (OK, value),
            Err(error) => ("409 Conflict", json!({"error": error})),
        },
        _ => (BAD_REQUEST, json!({"error": "Unsupported control request"})),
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
    let client_id = format!("web-{}", uuid::Uuid::new_v4());
    let register = |ttl_secs| {
        dashboard
            .controls
            .send(ControlCommand::RegisterInteractive {
                client_id: client_id.clone(),
                ttl_secs,
            })
    };
    let mut heartbeat = time::interval(Duration::from_secs(5));
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);
    heartbeat.tick().await;
    let reader = EventReader::open(dashboard.dir.events_path());
    let _ = tokio::select! {
        () = stop.cancelled() => None,
        result = register(15) => Some(result),
    };
    let result = tokio::select! {
        () = stop.cancelled() => Ok(()),
        _ = input.read_u8() => Ok(()),
        result = stream_events(&mut output, reader) => result,
        () = async {
            loop {
                heartbeat.tick().await;
                let _ = register(15).await;
            }
        } => Ok(())
    };
    let _ = register(0).await;
    result
}

async fn stream_events(
    mut output: impl AsyncWrite + Unpin,
    mut reader: EventReader,
) -> io::Result<()> {
    let mut last_sent = time::Instant::now();
    let mut initial = true;
    loop {
        let (next, batch) = tokio::task::spawn_blocking(move || {
            let batch = reader.poll_observed_batch(BATCH_SIZE);
            (reader, batch)
        })
        .await
        .map_err(io::Error::other)?;
        reader = next;
        let batch = match batch {
            Ok(batch) => batch,
            Err(error) => {
                let message = json!({"message": error.to_string()});
                let data = format!("event: read-error\ndata: {message}\n\n");
                return timed(output.write_all(data.as_bytes())).await;
            }
        };
        let caught_up = batch.len() < BATCH_SIZE;
        for record in batch {
            let event = serde_json::to_string(&record.event).map_err(io::Error::other)?;
            let data = format!("event: run\ndata: {event}\n\n");
            timed(output.write_all(data.as_bytes())).await?;
        }
        if caught_up && initial {
            timed(output.write_all(b"event: ready\ndata: {}\n\n")).await?;
            initial = false;
        }
        if caught_up {
            time::sleep(Duration::from_millis(250)).await;
        } else {
            tokio::task::yield_now().await;
        }
        if last_sent.elapsed() >= Duration::from_secs(2) {
            timed(output.write_all(b": keepalive\n\n")).await?;
            last_sent = time::Instant::now();
        }
    }
}

#[cfg(test)]
mod tests;
