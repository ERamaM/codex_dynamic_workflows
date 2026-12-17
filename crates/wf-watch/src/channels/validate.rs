use serde_json::{Map, Value, json};

const MAX_ID_BYTES: usize = 128;
const MAX_SOURCE_BYTES: usize = 128;
const MAX_EVENT_ID_BYTES: usize = 256;
const MAX_KIND_BYTES: usize = 128;
const MAX_SUBJECT_BYTES: usize = 4096;
const MAX_FILTER_BYTES: usize = 2048;
const MAX_SOURCE_CURSOR_BYTES: usize = 512;
const MAX_ACTION_BYTES: usize = 16 * 1024;
const MAX_PAYLOAD_BYTES: usize = 64 * 1024;
const MAX_KINDS: usize = 64;

#[derive(Debug)]
pub(crate) struct CreateInput {
    pub id: String,
    pub source_id: String,
    pub kinds: Vec<String>,
    pub filter: Option<String>,
    pub expires_at: u64,
    pub action: Value,
}

#[derive(Debug)]
pub(crate) struct EventInput {
    pub source_id: String,
    pub event_id: String,
    pub occurred_at: u64,
    pub kind: String,
    pub subject: String,
    pub source_cursor: String,
    pub payload_bytes: Option<u64>,
    pub causes: Vec<String>,
}

pub(crate) fn request_object(req: &Value) -> Result<&Map<String, Value>, String> {
    req.as_object()
        .ok_or_else(|| "channel request must be a JSON object".into())
}

pub(crate) fn ensure_fields(object: &Map<String, Value>, allowed: &[&str]) -> Result<(), String> {
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unknown channel request field: {key}"));
        }
    }
    Ok(())
}

pub(crate) fn required_str<'a>(
    object: &'a Map<String, Value>,
    field: &str,
) -> Result<&'a str, String> {
    object
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("channel request requires string field: {field}"))
}

pub(crate) fn required_u64(object: &Map<String, Value>, field: &str) -> Result<u64, String> {
    object
        .get(field)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("channel request requires integer field: {field}"))
}

fn valid_token(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'))
}

fn valid_portable_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_ID_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn valid_bounded_text(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

fn valid_kind(value: &str) -> bool {
    value == "*" || valid_token(value, MAX_KIND_BYTES)
}

fn valid_subject(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_SUBJECT_BYTES && !value.contains('\0')
}

fn parse_kinds(object: &Map<String, Value>) -> Result<Vec<String>, String> {
    let items = object
        .get("kinds")
        .and_then(Value::as_array)
        .ok_or_else(|| "channel request requires kinds array".to_owned())?;
    if items.is_empty() || items.len() > MAX_KINDS {
        return Err("channel kinds must contain 1 to 64 entries".into());
    }
    let mut kinds = Vec::with_capacity(items.len());
    for item in items {
        let kind = item
            .as_str()
            .ok_or_else(|| "channel kinds must be strings".to_owned())?;
        if !valid_kind(kind) {
            return Err("invalid channel kind".into());
        }
        if !kinds.iter().any(|existing| existing == kind) {
            kinds.push(kind.to_owned());
        }
    }
    Ok(kinds)
}

fn parse_filter(object: &Map<String, Value>) -> Result<Option<String>, String> {
    match object.get("filter") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => {
            if value.len() > MAX_FILTER_BYTES || value.contains('\0') {
                return Err("channel filter exceeds bounds".into());
            }
            Ok(Some(value.clone()))
        }
        Some(_) => Err("channel filter must be a string".into()),
    }
}

fn validate_workflow_action(object: &Map<String, Value>) -> Result<(), String> {
    for key in object.keys() {
        if !matches!(key.as_str(), "workflow" | "digest" | "sandbox" | "args") {
            return Err(format!("unknown workflow action field: {key}"));
        }
    }
    let workflow = object
        .get("workflow")
        .and_then(Value::as_str)
        .ok_or("workflow action requires workflow")?;
    if !valid_bounded_text(workflow, MAX_ID_BYTES) {
        return Err("invalid workflow action name".into());
    }
    let digest = object
        .get("digest")
        .and_then(Value::as_str)
        .ok_or("workflow action requires digest")?;
    if !valid_bounded_text(digest, 256) {
        return Err("invalid workflow action digest".into());
    }
    let sandbox = object
        .get("sandbox")
        .and_then(Value::as_str)
        .ok_or("workflow action requires sandbox")?;
    if !matches!(sandbox, "read-only" | "workspace-write") {
        return Err("workflow action sandbox is not allowed".into());
    }
    match object.get("args") {
        Some(Value::Object(_)) => Ok(()),
        _ => Err("workflow action args must be a JSON object".into()),
    }
}

fn parse_action(object: &Map<String, Value>) -> Result<Value, String> {
    let action = match object.get("action") {
        None | Some(Value::Null) => return Ok(json!("notify")),
        Some(Value::String(value)) => {
            if !valid_bounded_text(value, 256) {
                return Err("invalid channel action".into());
            }
            Value::String(value.clone())
        }
        Some(Value::Object(value)) => Value::Object(value.clone()),
        Some(_) => return Err("channel action must be a string or object".into()),
    };
    let encoded = serde_json::to_vec(&action).map_err(|error| error.to_string())?;
    if encoded.len() > MAX_ACTION_BYTES {
        return Err("channel action exceeds its byte bound".into());
    }
    let lower = String::from_utf8_lossy(&encoded).to_ascii_lowercase();
    if lower.contains("danger-full-access") || lower.contains("dangerously-bypass") {
        return Err("dangerous sandbox settings are not allowed in channel actions".into());
    }
    if let Value::Object(object) = &action {
        if object.contains_key("sandbox") {
            let sandbox = object
                .get("sandbox")
                .and_then(Value::as_str)
                .ok_or("channel action sandbox must be a string")?;
            if !matches!(sandbox, "read-only" | "workspace-write") {
                return Err("channel action sandbox is not allowed".into());
            }
        }
        if object.contains_key("workflow") {
            validate_workflow_action(object)?;
        }
    }
    Ok(action)
}

pub(crate) fn parse_create(
    object: &Map<String, Value>,
    now_ms: u64,
) -> Result<CreateInput, String> {
    let id = required_str(object, "id")?;
    if !valid_portable_id(id) {
        return Err("invalid subscription id".into());
    }
    let source_id = required_str(object, "sourceId")?;
    if !valid_token(source_id, MAX_SOURCE_BYTES) {
        return Err("invalid subscription sourceId".into());
    }
    let kinds = parse_kinds(object)?;
    let filter = parse_filter(object)?;
    let expires_at = required_u64(object, "expiresAt")?;
    if expires_at <= now_ms {
        return Err("subscription expiresAt must be in the future".into());
    }
    let action = parse_action(object)?;
    Ok(CreateInput {
        id: id.to_owned(),
        source_id: source_id.to_owned(),
        kinds,
        filter,
        expires_at,
        action,
    })
}

pub(crate) fn parse_event(value: &Value) -> Result<EventInput, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "channel event must be a JSON object".to_owned())?;
    ensure_fields(
        object,
        &[
            "sourceId",
            "eventId",
            "occurredAt",
            "kind",
            "subject",
            "cursor",
            "payload",
            "trust",
        ],
    )?;
    let source_id = required_str(object, "sourceId")?;
    if !valid_token(source_id, MAX_SOURCE_BYTES) {
        return Err("invalid channel event sourceId".into());
    }
    let event_id = required_str(object, "eventId")?;
    if !valid_bounded_text(event_id, MAX_EVENT_ID_BYTES) {
        return Err("invalid channel event eventId".into());
    }
    let occurred_at = required_u64(object, "occurredAt")?;
    let kind = required_str(object, "kind")?;
    if !valid_kind(kind) {
        return Err("invalid channel event kind".into());
    }
    let subject = required_str(object, "subject")?;
    if !valid_subject(subject) {
        return Err("invalid channel event subject".into());
    }
    let source_cursor = required_str(object, "cursor")?;
    if !valid_bounded_text(source_cursor, MAX_SOURCE_CURSOR_BYTES) {
        return Err("invalid channel event cursor".into());
    }
    let payload_bytes = match object.get("payload") {
        None | Some(Value::Null) => None,
        Some(payload) => {
            let encoded = serde_json::to_vec(payload).map_err(|error| error.to_string())?;
            if encoded.len() > MAX_PAYLOAD_BYTES {
                return Err("channel event payload exceeds 64 KiB".into());
            }
            Some(u64::try_from(encoded.len()).map_err(|error| error.to_string())?)
        }
    };
    let mut causes = Vec::new();
    if let Some(payload) = object.get("payload") {
        for key in [
            "causedByRule",
            "causedByRun",
            "causedByWorkflow",
            "causedByEvent",
        ] {
            if let Some(id) = payload.get(key) {
                let id = id
                    .as_str()
                    .filter(|id| valid_portable_id(id))
                    .ok_or("invalid causality marker")?;
                causes.push(id.to_owned());
            }
        }
    }
    Ok(EventInput {
        causes,
        source_id: source_id.to_owned(),
        event_id: event_id.to_owned(),
        occurred_at,
        kind: kind.to_owned(),
        subject: subject.to_owned(),
        source_cursor: source_cursor.to_owned(),
        payload_bytes,
    })
}
