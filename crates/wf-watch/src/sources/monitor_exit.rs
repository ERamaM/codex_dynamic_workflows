use super::{MONITOR_EXITED_KIND, build_event, sanitize_text, stable_event_id, validate_source_id};
use crate::MonitorEnd;
use serde_json::{Value, json};
use std::{fs::File, io::Read, path::Path};

/// Maximum persisted monitor state/result size read by the exit adapter.
pub const MAX_MONITOR_STATE_BYTES: u64 = 64 * 1024;
const MAX_MONITOR_ID_BYTES: usize = 128;

/// Convert an existing monitor termination into a deterministic
/// `monitor.exited` contract event.
///
/// Repeated observations of the same `MonitorEnd` for the same monitor id
/// produce the same `eventId`, allowing `channels::dispatch` deduplication.
///
/// # Errors
/// Rejects invalid identifiers or an event that cannot be bounded.
pub fn monitor_exit_event(
    source_id: &str,
    monitor_id: &str,
    end: &MonitorEnd,
    now_ms: u64,
) -> Result<Value, String> {
    validate_source_id(source_id)?;
    if monitor_id.is_empty()
        || monitor_id.len() > MAX_MONITOR_ID_BYTES
        || monitor_id.chars().any(char::is_control)
    {
        return Err("invalid monitor id".into());
    }
    let subject = sanitize_text(monitor_id, MAX_MONITOR_ID_BYTES);
    let end_value =
        serde_json::to_value(end).map_err(|_| "cannot encode monitor end".to_string())?;
    let material =
        serde_json::to_string(&end_value).map_err(|_| "cannot encode monitor end".to_string())?;
    let event_id = stable_event_id(MONITOR_EXITED_KIND, &subject, &material);
    build_event(
        source_id,
        &event_id,
        now_ms,
        MONITOR_EXITED_KIND,
        &subject,
        Some(json!({
            "monitorId": subject.clone(),
            "end": end_value,
        })),
    )
}

/// Poll a persisted watcher state or monitor result JSON document and emit a
/// `monitor.exited` event once a terminal `end` is recorded.
///
/// Accepts either a watcher state object (`{"status": "...", "end": {...}}`)
/// or a direct serialized [`MonitorEnd`]. Returns `Ok(None)` while the monitor
/// has not produced a terminal outcome. Reads are capped at
/// [`MAX_MONITOR_STATE_BYTES`] and refuse linked paths.
///
/// # Errors
/// Rejects relative or linked paths, oversized/corrupt state files and
/// malformed terminal outcomes.
pub fn poll_monitor_exit(
    state_path: &Path,
    source_id: &str,
    monitor_id: &str,
    now_ms: u64,
) -> Result<Option<Value>, String> {
    validate_source_id(source_id)?;
    if !state_path.is_absolute() {
        return Err("monitor state path must be absolute".into());
    }
    crate::session::refuse_links(state_path)?;
    if !state_path
        .try_exists()
        .map_err(|_| "cannot inspect monitor state".to_string())?
    {
        return Ok(None);
    }
    let bytes = read_bounded(state_path)?;
    let document: Value = serde_json::from_slice(&bytes)
        .map_err(|_| "monitor state is not valid JSON".to_string())?;
    let end_value = match document.get("end") {
        Some(Value::Null) | None => {
            if document.get("type").and_then(Value::as_str).is_some() {
                &document
            } else {
                return Ok(None);
            }
        }
        Some(end) => end,
    };
    let end: MonitorEnd = serde_json::from_value(end_value.clone())
        .map_err(|_| "monitor state has an invalid terminal outcome".to_string())?;
    monitor_exit_event(source_id, monitor_id, &end, now_ms).map(Some)
}

fn read_bounded(path: &Path) -> Result<Vec<u8>, String> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Vec::new());
        }
        Err(_) => return Err("cannot inspect monitor state".into()),
    };
    if wf_core::is_symlink_metadata(&metadata) || !metadata.is_file() {
        return Err("monitor state must be a regular unlinked file".into());
    }
    if metadata.len() > MAX_MONITOR_STATE_BYTES {
        return Err("monitor state exceeds 64 KiB limit".into());
    }
    let mut file = File::open(path).map_err(|_| "cannot open monitor state".to_string())?;
    let mut bytes = Vec::new();
    let limit = MAX_MONITOR_STATE_BYTES + 1;
    file.by_ref()
        .take(limit)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read monitor state".to_string())?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_MONITOR_STATE_BYTES {
        return Err("monitor state exceeds 64 KiB limit".into());
    }
    Ok(bytes)
}
