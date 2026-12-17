use super::webhook::{parse_github_webhook, validate_secret, verify_webhook_signature};
use super::{unix_ms_now, validate_source_id};
use serde_json::Value;
use std::{
    collections::{HashSet, VecDeque},
    fmt,
    net::SocketAddr,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_util::sync::CancellationToken;

/// Maximum HTTP request header block size in bytes.
pub const MAX_HEADER_BYTES: usize = 8 * 1024;
/// Maximum number of HTTP request headers accepted.
pub const MAX_REQUEST_HEADERS: usize = 64;
const MAX_REQUEST_BYTES: usize = MAX_HEADER_BYTES + 4 + super::MAX_WEBHOOK_BYTES;
const MAX_DEDUP_ENTRIES: usize = 4096;
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_PATH_BYTES: usize = 128;
const MAX_EVENT_NAME_BYTES: usize = 64;
const MAX_DELIVERY_BYTES: usize = 128;

/// Opt-in configuration for a local GitHub webhook receiver.
///
/// Only loopback bind addresses are accepted. The secret is redacted from
/// `Debug` output and is never placed in URLs, responses or logs.
#[derive(Clone)]
pub struct LoopbackWebhookConfig {
    pub bind: SocketAddr,
    pub source_id: String,
    pub secret: String,
    pub path: String,
}

impl fmt::Debug for LoopbackWebhookConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LoopbackWebhookConfig")
            .field("bind", &self.bind)
            .field("source_id", &self.source_id)
            .field("secret", &"<redacted>")
            .field("path", &self.path)
            .finish()
    }
}

impl LoopbackWebhookConfig {
    /// Validate loopback binding, identifiers, path and secret bounds.
    ///
    /// # Errors
    /// Rejects non-loopback addresses, invalid source ids, unsafe paths and
    /// missing/oversized secrets.
    pub fn validate(&self) -> Result<(), String> {
        if !self.bind.ip().is_loopback() {
            return Err("webhook receiver only binds loopback addresses".into());
        }
        validate_source_id(&self.source_id)?;
        validate_secret(&self.secret)?;
        if self.path.is_empty()
            || self.path.len() > MAX_PATH_BYTES
            || !self.path.starts_with('/')
            || self
                .path
                .bytes()
                .any(|b| !b.is_ascii_graphic() || matches!(b, b'?' | b'#'))
        {
            return Err("invalid webhook receiver path".into());
        }
        Ok(())
    }
}

/// Bounded HTTP response returned to a webhook client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoopbackHttpResponse {
    pub status: u16,
    pub body: &'static str,
}

impl LoopbackHttpResponse {
    /// Render a complete HTTP/1.1 response with `Connection: close`.
    #[must_use]
    pub fn to_http_bytes(&self) -> Vec<u8> {
        let reason = status_reason(self.status);
        let response = format!(
            "HTTP/1.1 {} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{}",
            self.status,
            self.body.len(),
            self.body
        );
        response.into_bytes()
    }
}

#[derive(Debug, Default)]
struct BoundedSeen {
    queue: VecDeque<String>,
    set: HashSet<String>,
}

impl BoundedSeen {
    fn contains(&self, key: &str) -> bool {
        self.set.contains(key)
    }

    fn insert(&mut self, key: String) {
        if !self.set.insert(key.clone()) {
            return;
        }
        self.queue.push_back(key);
        while self.queue.len() > MAX_DEDUP_ENTRIES {
            if let Some(oldest) = self.queue.pop_front() {
                self.set.remove(&oldest);
            }
        }
    }
}

/// Pure state for request processing, signature verification and deduplication.
#[derive(Debug)]
pub struct LoopbackWebhookState {
    config: LoopbackWebhookConfig,
    seen: BoundedSeen,
}

impl LoopbackWebhookState {
    /// Create validated receiver state.
    ///
    /// # Errors
    /// Rejects configurations that fail [`LoopbackWebhookConfig::validate`].
    pub fn new(config: LoopbackWebhookConfig) -> Result<Self, String> {
        config.validate()?;
        Ok(Self {
            config,
            seen: BoundedSeen::default(),
        })
    }

    /// Access the validated receiver configuration.
    #[must_use]
    pub fn config(&self) -> &LoopbackWebhookConfig {
        &self.config
    }
}

/// Opt-in loopback webhook listener.
#[derive(Debug)]
pub struct LoopbackWebhook {
    listener: TcpListener,
    config: LoopbackWebhookConfig,
}

impl LoopbackWebhook {
    /// Bind an explicitly opted-in loopback listener.
    ///
    /// # Errors
    /// Rejects invalid configurations and bind failures.
    pub async fn bind(config: LoopbackWebhookConfig) -> Result<Self, String> {
        config.validate()?;
        let listener = TcpListener::bind(config.bind)
            .await
            .map_err(|_| "cannot bind loopback webhook listener".to_string())?;
        let local = listener
            .local_addr()
            .map_err(|_| "cannot inspect loopback webhook listener".to_string())?;
        if !local.ip().is_loopback() {
            return Err("webhook receiver only binds loopback addresses".into());
        }
        Ok(Self { listener, config })
    }

    /// Return the actual bound loopback address (useful with port 0).
    ///
    /// # Errors
    /// Reports an unavailable local address.
    pub fn local_addr(&self) -> Result<SocketAddr, String> {
        self.listener
            .local_addr()
            .map_err(|_| "cannot inspect loopback webhook listener".to_string())
    }

    /// Serve bounded requests until `shutdown` is cancelled.
    ///
    /// Each event is handed to `sink` only after signature verification,
    /// bounded parsing and duplicate checks. `sink` should call
    /// `channels::dispatch` with the ingest operation. A sink error returns
    /// HTTP 500 without adding the event to the duplicate cache.
    ///
    /// # Errors
    /// Returns only accept-loop failures; shutdown is a clean `Ok(())`.
    pub async fn serve<F>(self, mut sink: F, shutdown: CancellationToken) -> Result<(), String>
    where
        F: FnMut(Value) -> Result<(), String> + Send,
    {
        let mut state = LoopbackWebhookState::new(self.config)?;
        loop {
            let accepted = tokio::select! {
                biased;
                ()=shutdown.cancelled()=>break,
                result=self.listener.accept()=>result,
            };
            if let Ok((mut stream, _)) = accepted {
                let _ = tokio::time::timeout(
                    CONNECTION_TIMEOUT,
                    handle_connection(&mut stream, &mut state, &shutdown, &mut sink),
                )
                .await;
            } else {
                if shutdown.is_cancelled() {
                    break;
                }
                return Err("loopback webhook accept failed".into());
            }
        }
        Ok(())
    }
}

/// Handle one complete HTTP request buffer and return a bounded response.
///
/// This pure entry point verifies signatures over the original body bytes,
/// rejects duplicates before invoking `sink`, and never echoes request data or
/// secrets in responses.
#[must_use]
pub fn handle_loopback_http<F>(
    state: &mut LoopbackWebhookState,
    request: &[u8],
    now_ms: u64,
    sink: &mut F,
) -> LoopbackHttpResponse
where
    F: FnMut(Value) -> Result<(), String> + ?Sized,
{
    let parsed = match parse_http_request(request) {
        Ok(parsed) => parsed,
        Err(ParseError::TooLarge) => {
            return response(413, r#"{"error":"request too large"}"#);
        }
        Err(ParseError::BadRequest) => {
            return response(400, r#"{"error":"invalid request"}"#);
        }
    };
    if !parsed.method.eq_ignore_ascii_case("POST") {
        return response(405, r#"{"error":"method not allowed"}"#);
    }
    if parsed.path != state.config.path {
        return response(404, r#"{"error":"not found"}"#);
    }
    process_post(&state.config, &mut state.seen, &parsed, now_ms, sink)
}

fn process_post<F>(
    config: &LoopbackWebhookConfig,
    seen: &mut BoundedSeen,
    parsed: &ParsedRequest<'_>,
    now_ms: u64,
    sink: &mut F,
) -> LoopbackHttpResponse
where
    F: FnMut(Value) -> Result<(), String> + ?Sized,
{
    if let Some(content_type) = parsed.header("content-type") {
        let media_type = content_type
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if media_type != "application/json" {
            return response(415, r#"{"error":"unsupported media type"}"#);
        }
    }
    let Some(signature) = parsed.header("x-hub-signature-256") else {
        return response(401, r#"{"error":"missing signature"}"#);
    };
    let Some(event_name) = parsed.header("x-github-event") else {
        return response(400, r#"{"error":"missing event"}"#);
    };
    let delivery = parsed.header("x-github-delivery");
    if event_name.is_empty()
        || event_name.len() > MAX_EVENT_NAME_BYTES
        || !event_name.bytes().all(|b| b.is_ascii_graphic())
    {
        return response(400, r#"{"error":"invalid event"}"#);
    }
    if let Some(delivery) = delivery
        && (delivery.is_empty()
            || delivery.len() > MAX_DELIVERY_BYTES
            || !delivery.bytes().all(|b| b.is_ascii_graphic()))
    {
        return response(400, r#"{"error":"invalid delivery"}"#);
    }
    if verify_webhook_signature(&config.secret, signature, parsed.body).is_err() {
        return response(403, r#"{"error":"invalid signature"}"#);
    }
    let Ok(event) =
        parse_github_webhook(&config.source_id, event_name, delivery, parsed.body, now_ms)
    else {
        return response(400, r#"{"error":"invalid event payload"}"#);
    };
    let event_id = event
        .get("eventId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let Some(event_id) = event_id else {
        return response(500, r#"{"error":"event rejected"}"#);
    };
    let event_key = format!("e:{event_id}");
    let delivery_key = delivery.map(|id| format!("d:{id}"));
    if seen.contains(&event_key)
        || delivery_key
            .as_deref()
            .is_some_and(|key| seen.contains(key))
    {
        return response(202, r#"{"status":"duplicate"}"#);
    }
    if sink(event).is_err() {
        return response(500, r#"{"error":"event rejected"}"#);
    }
    seen.insert(event_key);
    if let Some(key) = delivery_key {
        seen.insert(key);
    }
    response(202, r#"{"status":"accepted"}"#)
}

#[derive(Debug, Clone, Copy)]
enum ParseError {
    BadRequest,
    TooLarge,
}

#[derive(Debug)]
struct ParsedRequest<'a> {
    method: &'a str,
    path: &'a str,
    headers: Vec<(&'a str, &'a str)>,
    body: &'a [u8],
}

impl ParsedRequest<'_> {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| *value)
    }
}

fn parse_http_request(request: &[u8]) -> Result<ParsedRequest<'_>, ParseError> {
    let Some(header_end) = find_bytes(request, b"\r\n\r\n") else {
        return Err(if request.len() > MAX_HEADER_BYTES {
            ParseError::TooLarge
        } else {
            ParseError::BadRequest
        });
    };
    if header_end > MAX_HEADER_BYTES {
        return Err(ParseError::TooLarge);
    }
    let header_text =
        std::str::from_utf8(&request[..header_end]).map_err(|_| ParseError::BadRequest)?;
    let mut lines = header_text.split("\r\n");
    let request_line = lines.next().ok_or(ParseError::BadRequest)?;
    let mut parts = request_line.split(' ');
    let method = parts.next().ok_or(ParseError::BadRequest)?;
    let target = parts.next().ok_or(ParseError::BadRequest)?;
    let version = parts.next().ok_or(ParseError::BadRequest)?;
    if parts.next().is_some()
        || !matches!(version, "HTTP/1.1" | "HTTP/1.0")
        || method.is_empty()
        || target.is_empty()
    {
        return Err(ParseError::BadRequest);
    }
    let headers = parse_header_lines(lines)?;
    let path = target;
    let length = content_length_from_headers(&headers)?;
    let body_start = header_end + 4;
    let expected_end = body_start.checked_add(length).ok_or(ParseError::TooLarge)?;
    if request.len() < expected_end {
        return Err(ParseError::BadRequest);
    }
    if request.len() > expected_end {
        return Err(ParseError::BadRequest);
    }
    if length > super::MAX_WEBHOOK_BYTES {
        return Err(ParseError::TooLarge);
    }
    Ok(ParsedRequest {
        method,
        path,
        headers,
        body: &request[body_start..expected_end],
    })
}

fn parse_header_lines<'a>(
    lines: impl Iterator<Item = &'a str>,
) -> Result<Vec<(&'a str, &'a str)>, ParseError> {
    let mut headers = Vec::new();
    for line in lines {
        if headers.len() >= MAX_REQUEST_HEADERS {
            return Err(ParseError::TooLarge);
        }
        let (name, value) = line.split_once(':').ok_or(ParseError::BadRequest)?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(ParseError::BadRequest);
        }
        let value = value.trim_matches(|ch| ch == ' ' || ch == '\t');
        if value.bytes().any(|b| b.is_ascii_control()) {
            return Err(ParseError::BadRequest);
        }
        headers.push((name, value));
    }
    Ok(headers)
}

fn content_length_from_headers(headers: &[(&str, &str)]) -> Result<usize, ParseError> {
    let mut found = None;
    for (name, value) in headers {
        if !name.eq_ignore_ascii_case("content-length") {
            continue;
        }
        if found.is_some() || value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ParseError::BadRequest);
        }
        let length = value.parse::<usize>().map_err(|_| ParseError::BadRequest)?;
        found = Some(length);
    }
    let length = found.ok_or(ParseError::BadRequest)?;
    if length > super::MAX_WEBHOOK_BYTES {
        return Err(ParseError::TooLarge);
    }
    Ok(length)
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn response(status: u16, body: &'static str) -> LoopbackHttpResponse {
    LoopbackHttpResponse { status, body }
}

fn status_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        500 => "Internal Server Error",
        _ => "Error",
    }
}

#[derive(Debug, Clone, Copy)]
enum ReadError {
    Closed,
    BadRequest,
    TooLarge,
}

async fn handle_connection<F>(
    stream: &mut TcpStream,
    state: &mut LoopbackWebhookState,
    shutdown: &CancellationToken,
    sink: &mut F,
) where
    F: FnMut(Value) -> Result<(), String> + Send,
{
    let request = tokio::select! {
        biased;
        ()=shutdown.cancelled()=>return,
        result=read_http_request(stream)=>result,
    };
    let response = match request {
        Ok(bytes) => handle_loopback_http(state, &bytes, unix_ms_now(), sink),
        Err(ReadError::Closed) => return,
        Err(ReadError::BadRequest) => response(400, r#"{"error":"invalid request"}"#),
        Err(ReadError::TooLarge) => response(413, r#"{"error":"request too large"}"#),
    };
    let bytes = response.to_http_bytes();
    tokio::select! {
        biased;
        ()=shutdown.cancelled()=>{},
        _=stream.write_all(&bytes)=>{},
    }
    let _ = stream.shutdown().await;
}

async fn read_http_request(stream: &mut TcpStream) -> Result<Vec<u8>, ReadError> {
    let mut buffer = Vec::with_capacity(4096);
    let mut chunk = [0_u8; 4096];
    loop {
        if let Some(header_end) = find_bytes(&buffer, b"\r\n\r\n") {
            if header_end > MAX_HEADER_BYTES {
                return Err(ReadError::TooLarge);
            }
            let header_text =
                std::str::from_utf8(&buffer[..header_end]).map_err(|_| ReadError::BadRequest)?;
            let length = content_length_from_text(header_text)?;
            let total = header_end
                .checked_add(4)
                .and_then(|value| value.checked_add(length))
                .ok_or(ReadError::TooLarge)?;
            if total > MAX_REQUEST_BYTES {
                return Err(ReadError::TooLarge);
            }
            if buffer.len() >= total {
                buffer.truncate(total);
                return Ok(buffer);
            }
        } else if buffer.len() > MAX_HEADER_BYTES + 4 {
            return Err(ReadError::TooLarge);
        }
        let read = stream
            .read(&mut chunk)
            .await
            .map_err(|_| ReadError::Closed)?;
        if read == 0 {
            if buffer.is_empty() {
                return Err(ReadError::Closed);
            }
            return Ok(buffer);
        }
        if buffer.len() + read > MAX_REQUEST_BYTES {
            return Err(ReadError::TooLarge);
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
}

fn content_length_from_text(header_text: &str) -> Result<usize, ReadError> {
    let mut lines = header_text.split("\r\n");
    let _request_line = lines.next().ok_or(ReadError::BadRequest)?;
    let mut found = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            return Err(ReadError::BadRequest);
        };
        if !name.eq_ignore_ascii_case("content-length") {
            continue;
        }
        let value = value.trim_matches(|ch| ch == ' ' || ch == '\t');
        if found.is_some() || value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ReadError::BadRequest);
        }
        let length = value.parse::<usize>().map_err(|_| ReadError::BadRequest)?;
        if length > super::MAX_WEBHOOK_BYTES {
            return Err(ReadError::TooLarge);
        }
        found = Some(length);
    }
    found.ok_or(ReadError::BadRequest)
}
