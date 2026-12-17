//! Persistent host boundary for the per-run M17 team board.
use crate::team::TeamBoard;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use wf_core::HostRead;
use wf_store::JournalEntry;

pub(crate) const TEAM_OCCURRENCE: u32 = u32::MAX;
const SNAPSHOT_TYPE: &str = "team_snapshot";
const SNAPSHOT_VERSION: u64 = 1;
const MAX_SNAPSHOT_BYTES: usize = 8 * 1024 * 1024;
const MAX_REQUEST_BYTES: usize = 1024 * 1024;
const MAX_ACTOR_BYTES: usize = 128;
const MAX_OP_BYTES: usize = 64;
const FORBIDDEN_FIELDS: [&str; 3] = ["actor", "sender", "from"];

pub(crate) struct TeamSnapshot {
    pub(crate) board: TeamBoard,
    pub(crate) plan: Value,
}

pub(crate) fn digest_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    Sha256::digest(bytes)
        .iter()
        .flat_map(|byte| {
            [
                char::from(HEX[usize::from(byte >> 4)]),
                char::from(HEX[usize::from(byte & 0x0f)]),
            ]
        })
        .collect()
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn validate_actor(actor: &str) -> Result<(), String> {
    if actor.is_empty() || actor.len() > MAX_ACTOR_BYTES || actor.chars().any(char::is_control) {
        return Err("invalid team actor".into());
    }
    Ok(())
}

fn validate_request(request: &Value) -> Result<(), String> {
    let object = request
        .as_object()
        .ok_or_else(|| "team request must be an object".to_owned())?;
    if let Some(field) = FORBIDDEN_FIELDS
        .iter()
        .copied()
        .find(|field| object.contains_key(*field))
    {
        return Err(format!(
            "team request must not include sender field: {field}"
        ));
    }
    let op = object
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| "team request requires a string op".to_owned())?;
    if op.is_empty() || op.len() > MAX_OP_BYTES {
        return Err("invalid team op".into());
    }
    Ok(())
}

pub(crate) fn validate_call(actor: &str, request: &Value) -> Result<(), String> {
    validate_actor(actor)?;
    validate_request(request)
}

pub(crate) fn parse_call(actor: String, encoded: &str) -> Result<(String, Value), String> {
    if encoded.len() > MAX_REQUEST_BYTES {
        return Err(format!("team request exceeds {MAX_REQUEST_BYTES} bytes"));
    }
    let request: Value = serde_json::from_str(encoded).map_err(|error| error.to_string())?;
    validate_call(&actor, &request)?;
    Ok((actor, request))
}

fn validate_plan(plan: &Value) -> Result<(), String> {
    let object = plan
        .as_object()
        .ok_or_else(|| "team snapshot plan must be an object".to_owned())?;
    if object.get("op").and_then(Value::as_str) != Some("create") {
        return Err("team snapshot plan must be a create request".into());
    }
    if !object.get("members").is_some_and(Value::is_array)
        || !object.get("tasks").is_some_and(Value::is_array)
    {
        return Err("team snapshot plan must include members and tasks".into());
    }
    if object.contains_key("plan") != object.contains_key("input") {
        return Err("team snapshot plan and input must be provided together".into());
    }
    Ok(())
}

/// Build the private, versioned team journal entry.
/// # Errors
/// Rejects invalid plans or oversized snapshots.
pub fn encode_snapshot(board: &TeamBoard, plan: &Value) -> Result<HostRead, String> {
    validate_plan(plan)?;
    board.validate_persisted()?;
    let board_value = serde_json::to_value(board).map_err(|error| error.to_string())?;
    let board_bytes = serde_json::to_vec(&board_value).map_err(|error| error.to_string())?;
    if board_bytes.len() > MAX_SNAPSHOT_BYTES {
        return Err("team snapshot exceeds 8388608 bytes".into());
    }
    let key = digest_hex(&board_bytes);
    let envelope = json!({
        "type": SNAPSHOT_TYPE,
        "version": SNAPSHOT_VERSION,
        "plan": plan,
        "board": board_value,
    });
    let result: Result<Value, String> = Ok(envelope);
    let payload = serde_json::to_vec(&result).map_err(|error| error.to_string())?;
    if payload.len() > MAX_SNAPSHOT_BYTES {
        return Err("team snapshot exceeds 8388608 bytes".into());
    }
    let sha256 = digest_hex(&payload);
    Ok(HostRead {
        key,
        occurrence: TEAM_OCCURRENCE,
        sha256,
        result,
    })
}

pub(crate) fn decode_snapshot(read: &HostRead) -> Result<Option<TeamSnapshot>, String> {
    if read.occurrence != TEAM_OCCURRENCE {
        return Ok(None);
    }
    if !valid_digest(&read.key) || !valid_digest(&read.sha256) {
        return Err("invalid team snapshot digest".into());
    }
    let value = read
        .result
        .as_ref()
        .map_err(|_| "invalid team snapshot record".to_owned())?;
    let payload = serde_json::to_vec(&read.result).map_err(|error| error.to_string())?;
    if payload.len() > MAX_SNAPSHOT_BYTES || digest_hex(&payload) != read.sha256 {
        return Err("invalid team snapshot digest".into());
    }
    let object = value
        .as_object()
        .ok_or_else(|| "invalid team snapshot schema".to_owned())?;
    if object.len() != 4
        || object.get("type").and_then(Value::as_str) != Some(SNAPSHOT_TYPE)
        || !object.contains_key("version")
        || !object.contains_key("plan")
        || !object.contains_key("board")
    {
        return Err("invalid team snapshot schema".into());
    }
    let version = object
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| "invalid team snapshot version".to_owned())?;
    if version != SNAPSHOT_VERSION {
        return Err(format!("unsupported team snapshot version: {version}"));
    }
    let plan = object
        .get("plan")
        .ok_or_else(|| "invalid team snapshot schema".to_owned())?;
    validate_plan(plan)?;
    let board_value = object
        .get("board")
        .ok_or_else(|| "invalid team snapshot schema".to_owned())?;
    let board_bytes = serde_json::to_vec(board_value).map_err(|error| error.to_string())?;
    if board_bytes.len() > MAX_SNAPSHOT_BYTES || digest_hex(&board_bytes) != read.key {
        return Err("invalid team snapshot board digest".into());
    }
    let board: TeamBoard = serde_json::from_value(board_value.clone())
        .map_err(|error| format!("invalid team snapshot board: {error}"))?;
    board.validate_persisted()?;
    Ok(Some(TeamSnapshot {
        board,
        plan: plan.clone(),
    }))
}

/// Return the latest public team board recorded in a run journal.
/// # Errors
/// Rejects corrupted, unsupported or oversized reserved team snapshots.
pub fn team_status(entries: &[JournalEntry]) -> Result<Option<Value>, String> {
    let mut board = None;
    for entry in entries {
        if let JournalEntry::HostRead { read, .. } = entry
            && let Some(snapshot) = decode_snapshot(read)?
        {
            board = Some(snapshot.board);
        }
    }
    Ok(board.map(|board| board.summary_board()))
}
