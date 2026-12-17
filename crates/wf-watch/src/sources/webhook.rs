use super::github::{actions_event, pull_request_event, validate_repository};
use super::{sanitize_text, validate_source_id};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::Value;
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// Maximum webhook secret length in bytes.
pub const MAX_SECRET_BYTES: usize = 4096;
/// Maximum raw webhook body size in bytes (64 KiB, checked before parsing).
pub const MAX_WEBHOOK_BYTES: usize = 64 * 1024;
const MAX_DELIVERY_BYTES: usize = 128;
const MAX_EVENT_NAME_BYTES: usize = 64;

/// Verified webhook headers selected from an HTTP request.
#[derive(Debug, Clone, Copy)]
pub struct WebhookHeaders<'a> {
    pub event: &'a str,
    pub delivery: Option<&'a str>,
    pub signature: &'a str,
}

/// Verify an HMAC-SHA-256 webhook signature over the original request bytes.
///
/// The signature must have the form `sha256=<64 hex characters>`. Comparison
/// uses the constant-time verification provided by `hmac`. The body is capped
/// at [`MAX_WEBHOOK_BYTES`] and is not interpreted here.
///
/// # Errors
/// Rejects missing/oversized secrets, oversized bodies, malformed signatures
/// and mismatched MACs with sanitized errors that never include the secret.
pub fn verify_webhook_signature(secret: &str, signature: &str, body: &[u8]) -> Result<(), String> {
    validate_secret(secret)?;
    if body.len() > MAX_WEBHOOK_BYTES {
        return Err("webhook body exceeds 64 KiB limit".into());
    }
    if signature.len() != 7 + 64 {
        return Err("invalid webhook signature format".into());
    }
    let Some(hex) = signature.strip_prefix("sha256=") else {
        return Err("invalid webhook signature format".into());
    };
    let expected =
        decode_hex_32(hex).ok_or_else(|| "invalid webhook signature format".to_string())?;
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .map_err(|_| "invalid webhook secret".to_string())?;
    mac.update(body);
    mac.verify_slice(&expected)
        .map_err(|_| "invalid webhook signature".to_string())
}

pub(crate) fn validate_secret(secret: &str) -> Result<(), String> {
    if secret.is_empty() || secret.len() > MAX_SECRET_BYTES {
        return Err("webhook secret must be 1..=4096 bytes".into());
    }
    Ok(())
}

fn decode_hex_32(hex: &str) -> Option<[u8; 32]> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut output = [0_u8; 32];
    for (index, pair) in bytes.as_chunks::<2>().0.iter().enumerate() {
        let high = hex_value(pair[0])?;
        let low = hex_value(pair[1])?;
        output[index] = (high << 4) | low;
    }
    Some(output)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Verify a signed GitHub webhook and convert it to one contract event.
///
/// The HMAC is verified over the original `body` bytes before any JSON is
/// interpreted. Only `workflow_run` and `pull_request` events are accepted;
/// payloads are allowlisted, bounded and never include pull request bodies.
///
/// # Errors
/// Rejects invalid signatures, oversized/malformed bodies, unsupported event
/// names, invalid delivery ids and malformed GitHub payloads.
pub fn webhook_event(
    source_id: &str,
    secret: &str,
    headers: &WebhookHeaders<'_>,
    body: &[u8],
    now_ms: u64,
) -> Result<Value, String> {
    validate_source_id(source_id)?;
    verify_webhook_signature(secret, headers.signature, body)?;
    parse_github_webhook(source_id, headers.event, headers.delivery, body, now_ms)
}

pub(crate) fn parse_github_webhook(
    source_id: &str,
    event_name: &str,
    delivery: Option<&str>,
    body: &[u8],
    now_ms: u64,
) -> Result<Value, String> {
    validate_source_id(source_id)?;
    if body.len() > MAX_WEBHOOK_BYTES {
        return Err("webhook body exceeds 64 KiB limit".into());
    }
    if event_name.is_empty()
        || event_name.len() > MAX_EVENT_NAME_BYTES
        || !event_name.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err("invalid webhook event header".into());
    }
    if let Some(delivery) = delivery {
        validate_delivery(delivery)?;
    }
    let document: Value =
        serde_json::from_slice(body).map_err(|_| "webhook body is not valid JSON".to_string())?;
    match event_name {
        "workflow_run" => parse_workflow_run(source_id, &document, now_ms),
        "pull_request" => parse_pull_request(source_id, &document, now_ms),
        _ => Err("unsupported github webhook event".into()),
    }
}

fn validate_delivery(delivery: &str) -> Result<(), String> {
    if delivery.is_empty()
        || delivery.len() > MAX_DELIVERY_BYTES
        || !delivery.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err("invalid webhook delivery id".into());
    }
    Ok(())
}

fn webhook_repository(document: &Value) -> Result<String, String> {
    let repository = document
        .get("repository")
        .and_then(|value| value.get("full_name"))
        .and_then(Value::as_str)
        .ok_or_else(|| "webhook payload missing repository".to_string())?;
    validate_repository(repository)?;
    Ok(repository.to_string())
}

fn parse_workflow_run(source_id: &str, document: &Value, now_ms: u64) -> Result<Value, String> {
    let repository = webhook_repository(document)?;
    let run = document
        .get("workflow_run")
        .ok_or_else(|| "workflow_run webhook missing run".to_string())?;
    let action = optional_action(document);
    actions_event(source_id, &repository, run, action.as_deref(), now_ms)
}

fn parse_pull_request(source_id: &str, document: &Value, now_ms: u64) -> Result<Value, String> {
    let repository = webhook_repository(document)?;
    let pr = document
        .get("pull_request")
        .ok_or_else(|| "pull_request webhook missing pull_request".to_string())?;
    let number = document
        .get("number")
        .and_then(Value::as_u64)
        .or_else(|| pr.get("number").and_then(Value::as_u64))
        .ok_or_else(|| "pull_request webhook missing number".to_string())?;
    let action = optional_action(document);
    pull_request_event(
        source_id,
        &repository,
        number,
        pr,
        action.as_deref(),
        now_ms,
    )
}

fn optional_action(document: &Value) -> Option<String> {
    document
        .get("action")
        .and_then(Value::as_str)
        .map(|action| sanitize_text(action, 64))
        .filter(|action| !action.is_empty())
}
