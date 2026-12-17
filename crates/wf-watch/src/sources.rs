//! Bounded event source adapters for M21 channels.
//!
//! Every adapter returns channel contract event JSON:
//! `{sourceId, eventId, occurredAt, kind, subject, cursor, payload?}`.
//! Event identifiers are deterministic so `wf_watch::channels::dispatch` can
//! deduplicate repeated observations within a subscription destination. The
//! host, never the event payload, assigns the untrusted trust classification
//! and decides whether an event may be delivered or trigger a workflow.
//!
//! Integration API:
//! - File changes: [`poll_file`] with an absolute canonical project root and a
//!   safe relative path.
//! - Existing monitor exit: [`monitor_exit_event`] and [`poll_monitor_exit`].
//! - GitHub actions and pull requests: implement [`GitHubTransport`] with an
//!   authenticated, host-allowlisted transport and inject it into
//!   [`poll_actions`], [`poll_pull_requests`] or [`poll_pull_request`]. The
//!   adapters never read credentials and never build absolute URLs.
//! - Signed webhooks: [`verify_webhook_signature`] (HMAC-SHA-256 over the
//!   original bytes, constant-time comparison) and [`webhook_event`].
//! - Optional local receiver: [`LoopbackWebhook::bind`] only accepts loopback
//!   addresses, caps headers to 8 KiB and the body to 64 KiB, rejects duplicate
//!   deliveries, and stops promptly on the supplied shutdown token. Hand each
//!   emitted event to `channels::dispatch` with the `ingest` operation.
//!
//! CLI and MCP code must not expose raw ingest. Secrets are passed out of band
//! and are redacted from `Debug` output and omitted from URLs and errors.
mod file;
mod github;
mod monitor_exit;
mod receiver;
mod webhook;

pub use file::{MAX_FILE_BYTES, poll_file};
pub use github::{
    GitHubRequest, GitHubResponse, GitHubTransport, MAX_GITHUB_RESPONSE_BYTES, poll_actions,
    poll_pull_request, poll_pull_requests,
};
pub use monitor_exit::{MAX_MONITOR_STATE_BYTES, monitor_exit_event, poll_monitor_exit};
pub use receiver::{
    LoopbackHttpResponse, LoopbackWebhook, LoopbackWebhookConfig, LoopbackWebhookState,
    MAX_HEADER_BYTES, MAX_REQUEST_HEADERS, handle_loopback_http,
};
pub use webhook::{
    MAX_SECRET_BYTES, MAX_WEBHOOK_BYTES, WebhookHeaders, verify_webhook_signature, webhook_event,
};

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

/// Maximum accepted event kind length in bytes.
pub(crate) const MAX_KIND_BYTES: usize = 128;
/// Maximum accepted subject length in bytes.
pub(crate) const MAX_SUBJECT_BYTES: usize = 1024;
/// Maximum serialized payload size in bytes.
pub(crate) const MAX_PAYLOAD_BYTES: usize = 16 * 1024;
/// Maximum serialized event size in bytes.
pub(crate) const MAX_EVENT_BYTES: usize = 64 * 1024;
/// Maximum untrusted display text retained in payload fields.
pub(crate) const MAX_TEXT_BYTES: usize = 512;

/// Deterministic event kinds emitted by the built-in adapters.
pub const FILE_CHANGED_KIND: &str = "file.changed";
/// Monitor process termination event kind.
pub const MONITOR_EXITED_KIND: &str = "monitor.exited";
/// GitHub Actions workflow run event kind.
pub const GITHUB_ACTIONS_KIND: &str = "github.actions";
/// GitHub pull request event kind.
pub const GITHUB_PULL_REQUEST_KIND: &str = "github.pull_request";

/// Validate an opaque host-supplied identifier such as `sourceId`.
///
/// # Errors
/// Rejects empty, oversized or control/whitespace-containing identifiers.
pub fn validate_source_id(source_id: &str) -> Result<(), String> {
    if source_id.is_empty() || source_id.len() > 128 {
        return Err("source id must be 1..=128 bytes".into());
    }
    if source_id
        .bytes()
        .any(|b| !b.is_ascii_graphic() || matches!(b, b'?' | b'#' | b'&' | b'%'))
    {
        return Err("source id contains unsupported characters".into());
    }
    Ok(())
}

/// Hash bytes to lowercase hexadecimal SHA-256.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    encode_digest(&Sha256::digest(bytes))
}
fn encode_digest(digest: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(digest.len() * 2);
    for byte in digest {
        output.push(char::from(HEX[usize::from(byte >> 4)]));
        output.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    output
}

/// Build a deterministic event identifier from stable event material.
pub(crate) fn stable_event_id(kind: &str, subject: &str, material: &str) -> String {
    let mut input = String::with_capacity(kind.len() + subject.len() + material.len() + 16);
    input.push_str(kind);
    input.push('\n');
    input.push_str(subject);
    input.push('\n');
    input.push_str(material);
    sha256_hex(input.as_bytes())
}

/// Remove control characters and truncate untrusted text on a UTF-8 boundary.
pub(crate) fn sanitize_text(value: &str, max_bytes: usize) -> String {
    let mut output = String::new();
    for ch in value.chars() {
        if output.len() >= max_bytes {
            break;
        }
        let replacement = if ch.is_control() { ' ' } else { ch };
        let len = replacement.len_utf8();
        if output.len() + len > max_bytes {
            break;
        }
        output.push(replacement);
    }
    output
}

/// Read an optional untrusted string field as sanitized bounded text.
pub(crate) fn optional_text(value: Option<&Value>, max_bytes: usize) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(|text| sanitize_text(text, max_bytes))
}

/// Build and validate the channel event contract JSON object.
///
/// # Errors
/// Rejects invalid identifiers, oversized fields or oversized payloads.
pub(crate) fn build_event(
    source_id: &str,
    event_id: &str,
    occurred_at: u64,
    kind: &str,
    subject: &str,
    payload: Option<Value>,
) -> Result<Value, String> {
    validate_source_id(source_id)?;
    if event_id.is_empty()
        || event_id.len() > 128
        || !event_id.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("invalid event id".into());
    }
    if kind.is_empty() || kind.len() > MAX_KIND_BYTES || !kind.bytes().all(is_kind_byte) {
        return Err("invalid event kind".into());
    }
    let subject = sanitize_text(subject, MAX_SUBJECT_BYTES);
    if subject.is_empty() {
        return Err("event subject is required".into());
    }
    let mut event = Map::new();
    event.insert("sourceId".into(), Value::String(source_id.into()));
    event.insert("eventId".into(), Value::String(event_id.into()));
    event.insert("occurredAt".into(), Value::from(occurred_at));
    event.insert("kind".into(), Value::String(kind.into()));
    event.insert("subject".into(), Value::String(subject));
    event.insert("cursor".into(), Value::String(event_id.into()));
    if let Some(payload) = payload {
        let payload_bytes = serde_json::to_vec(&payload).map_err(|_| "invalid payload")?;
        if payload_bytes.len() > MAX_PAYLOAD_BYTES {
            return Err("event payload exceeds 16 KiB".into());
        }
        event.insert("payload".into(), payload);
    }
    let event = Value::Object(event);
    let event_bytes = serde_json::to_vec(&event).map_err(|_| "invalid event")?;
    if event_bytes.len() > MAX_EVENT_BYTES {
        return Err("event exceeds 64 KiB".into());
    }
    Ok(event)
}

fn is_kind_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b':' | b'/')
}

/// Current UTC milliseconds since the Unix epoch, saturating on errors.
pub(crate) fn unix_ms_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Parse a UTC timestamp in milliseconds from an untrusted JSON value.
pub(crate) fn parse_timestamp_ms(value: Option<&Value>, fallback: u64) -> u64 {
    value
        .and_then(Value::as_str)
        .and_then(|text| text.parse::<jiff::Timestamp>().ok())
        .and_then(|timestamp| u64::try_from(timestamp.as_millisecond()).ok())
        .unwrap_or(fallback)
}
