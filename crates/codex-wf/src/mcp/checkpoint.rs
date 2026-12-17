//! Caller-bound, read-only checkpoint MCP projections.
use crate::{commands, runner::WorkflowOwner};
use serde_json::{Map, Value, json};

pub(super) fn owner_id(owner: &WorkflowOwner) -> Result<String, String> {
    let bytes = serde_json::to_vec(owner).map_err(|error| error.to_string())?;
    Ok(format!("mcp:{}", commands::digest(&bytes)))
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

pub(super) fn list_response(value: Value, run_id: &str) -> Value {
    let mut object = ensure_object(value, "checkpoints");
    if !object.contains_key("checkpoints")
        && let Some(items) = object.get("items").cloned()
    {
        object.insert("checkpoints".into(), items);
    }
    object.insert("runId".into(), json!(run_id));
    object.insert("readOnly".into(), json!(true));
    object.insert("restoreVia".into(), json!("cli"));
    object.insert(
        "fallback".into(),
        commands::checkpoint::fallback_commands(run_id, None, None),
    );
    Value::Object(object)
}

pub(super) fn preview_response(value: Value, run_id: &str, checkpoint_id: &str) -> Value {
    let mut object = ensure_object(value, "preview");
    object.insert("runId".into(), json!(run_id));
    object.insert("checkpointId".into(), json!(checkpoint_id));
    object.insert("readOnly".into(), json!(true));
    object.insert("restoreVia".into(), json!("cli"));
    object.insert(
        "fallback".into(),
        commands::checkpoint::fallback_commands(run_id, Some(checkpoint_id), None),
    );
    Value::Object(object)
}

pub(super) fn compare_response(value: Value, run_id: &str, other_run_id: &str) -> Value {
    let mut object = ensure_object(value, "comparison");
    let mut fallback = commands::checkpoint::fallback_commands(run_id, None, None);
    if let Some(entry) = fallback.as_object_mut() {
        entry.insert(
            "compare".into(),
            json!(format!("codex-wf compare-runs {run_id} {other_run_id}")),
        );
    }
    object.insert("readOnly".into(), json!(true));
    object.insert("fallback".into(), fallback);
    Value::Object(object)
}
