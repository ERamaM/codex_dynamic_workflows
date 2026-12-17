//! Host-side invocation validation and sandbox ceiling policy for M18 workflows.
use serde_json::Value;
use wf_core::SandboxMode;
use wf_engine::WorkflowMeta;

const ULTRACODE: &str = "ultracode";
const MAX_TEXT_BYTES: usize = 16 * 1024;
const MAX_PATH_BYTES: usize = 1024;
const MAX_LIST_ITEMS: usize = 256;
const MAX_MODEL_BYTES: usize = 128;
const MAX_DISTRIBUTION: u64 = 16;

const REQUIRED_FIELDS: [&str; 5] = ["goal", "scope", "constraints", "acceptance", "mode"];
const ALLOWED_FIELDS: [&str; 7] = [
    "goal",
    "scope",
    "constraints",
    "acceptance",
    "mode",
    "distribution",
    "model",
];

fn is_ultracode(meta: &WorkflowMeta) -> bool {
    meta.name.eq_ignore_ascii_case(ULTRACODE)
}

/// Validate meta schema arguments and the stricter host contract for `ultracode`.
/// # Errors
/// Reports schema violations, unknown fields, unsafe scope paths or invalid distribution settings.
pub(crate) fn validate_meta_args(meta: &WorkflowMeta, args: &Value) -> Result<(), String> {
    meta.validate_args(args)?;
    if is_ultracode(meta) {
        validate_ultracode_args(args)?;
    }
    Ok(())
}

/// Narrow the effective sandbox ceiling. This never widens permissions.
pub(crate) fn narrow_meta_sandbox(meta: &mut WorkflowMeta, args: &Value) {
    if is_ultracode(meta)
        && meta.sandbox == SandboxMode::WorkspaceWrite
        && args.get("mode").and_then(Value::as_str) == Some("review")
    {
        meta.sandbox = SandboxMode::ReadOnly;
    }
}

/// Apply validation and the effective ceiling to a parsed workflow before preview or launch.
/// # Errors
/// Reports invalid workflow arguments or the stricter `ultracode` contract.
pub(crate) fn apply_invocation_policy(meta: &mut WorkflowMeta, args: &Value) -> Result<(), String> {
    validate_meta_args(meta, args)?;
    narrow_meta_sandbox(meta, args);
    Ok(())
}

fn validate_ultracode_args(args: &Value) -> Result<(), String> {
    let object = args
        .as_object()
        .ok_or_else(|| "ultracode args must be a JSON object".to_owned())?;
    for key in object.keys() {
        if !ALLOWED_FIELDS.contains(&key.as_str()) {
            return Err(format!("ultracode args contain unknown field: {key}"));
        }
    }
    for field in REQUIRED_FIELDS {
        if !object.contains_key(field) {
            return Err(format!("ultracode args missing required field: {field}"));
        }
    }
    validate_text(object.get("goal"), "goal", MAX_TEXT_BYTES)?;
    validate_scope(object.get("scope"))?;
    validate_string_array(object.get("constraints"), "constraints", false)?;
    validate_string_array(object.get("acceptance"), "acceptance", true)?;
    let mode = object
        .get("mode")
        .and_then(Value::as_str)
        .ok_or_else(|| "ultracode mode must be a string".to_owned())?;
    if !matches!(mode, "review" | "implement") {
        return Err("ultracode mode must be review or implement".into());
    }
    if let Some(distribution) = object.get("distribution") {
        validate_distribution(distribution)?;
    }
    if let Some(model) = object.get("model") {
        validate_model(model)?;
    }
    Ok(())
}

fn validate_text(value: Option<&Value>, field: &str, limit: usize) -> Result<(), String> {
    let text = value
        .and_then(Value::as_str)
        .ok_or_else(|| format!("ultracode {field} must be a string"))?;
    if text.trim().is_empty() || text.len() > limit {
        return Err(format!(
            "ultracode {field} must be nonempty and at most {limit} bytes"
        ));
    }
    Ok(())
}

fn validate_scope(value: Option<&Value>) -> Result<(), String> {
    let items = value
        .and_then(Value::as_array)
        .ok_or_else(|| "ultracode scope must be an array".to_owned())?;
    if items.is_empty() || items.len() > MAX_LIST_ITEMS {
        return Err("ultracode scope must contain 1 to 256 paths".into());
    }
    for item in items {
        let path = item
            .as_str()
            .ok_or_else(|| "ultracode scope entries must be strings".to_owned())?;
        validate_scope_path(path)?;
    }
    Ok(())
}

fn validate_scope_path(path: &str) -> Result<(), String> {
    if path.trim().is_empty()
        || path.len() > MAX_PATH_BYTES
        || path.starts_with(['/', '\\'])
        || path.contains(':')
        || path.chars().any(char::is_control)
    {
        return Err("ultracode scope paths must be repository-relative".into());
    }
    for component in path.split(['/', '\\']) {
        if component == ".." || component.eq_ignore_ascii_case(".git") {
            return Err("ultracode scope paths must stay inside the repository".into());
        }
    }
    Ok(())
}

fn validate_string_array(value: Option<&Value>, field: &str, nonempty: bool) -> Result<(), String> {
    let items = value
        .and_then(Value::as_array)
        .ok_or_else(|| format!("ultracode {field} must be an array"))?;
    if (nonempty && items.is_empty()) || items.len() > MAX_LIST_ITEMS {
        return Err(format!(
            "ultracode {field} has an invalid number of entries"
        ));
    }
    for item in items {
        let text = item
            .as_str()
            .ok_or_else(|| format!("ultracode {field} entries must be strings"))?;
        if text.trim().is_empty() || text.len() > MAX_TEXT_BYTES {
            return Err(format!(
                "ultracode {field} entries must be nonempty and at most {MAX_TEXT_BYTES} bytes"
            ));
        }
    }
    Ok(())
}

fn validate_distribution(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| "ultracode distribution must be an object".to_owned())?;
    for key in object.keys() {
        if !matches!(key.as_str(), "workers" | "parallelism") {
            return Err(format!("ultracode distribution has unknown field: {key}"));
        }
    }
    let workers = distribution_integer(object.get("workers"), "workers")?;
    let parallelism = distribution_integer(object.get("parallelism"), "parallelism")?;
    if parallelism > workers {
        return Err("ultracode distribution parallelism cannot exceed workers".into());
    }
    Ok(())
}

fn distribution_integer(value: Option<&Value>, field: &str) -> Result<u64, String> {
    let number = value
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("ultracode distribution {field} must be an integer"))?;
    if !(1..=MAX_DISTRIBUTION).contains(&number) {
        return Err(format!(
            "ultracode distribution {field} must be between 1 and {MAX_DISTRIBUTION}"
        ));
    }
    Ok(number)
}

fn validate_model(value: &Value) -> Result<(), String> {
    let model = value
        .as_str()
        .ok_or_else(|| "ultracode model must be a string".to_owned())?;
    if model.trim().is_empty()
        || model.len() > MAX_MODEL_BYTES
        || model.chars().any(char::is_control)
    {
        return Err("ultracode model is invalid".into());
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Focused policy fixtures and assertions only.
mod tests {
    use super::*;
    use serde_json::json;

    fn meta() -> WorkflowMeta {
        WorkflowMeta {
            name: "ultracode".into(),
            description: "fixture".into(),
            sandbox: SandboxMode::WorkspaceWrite,
            phases: vec![],
            when_to_use: None,
            args_schema: None,
            cache_by_repo_state: false,
        }
    }

    fn args(mode: &str) -> Value {
        json!({
            "goal":"Audit parser",
            "scope":["."],
            "constraints":["stay local"],
            "acceptance":["tests pass"],
            "mode":mode
        })
    }

    #[test]
    fn policy_narrows_only_review_and_never_widens_read_only() {
        let mut review = meta();
        narrow_meta_sandbox(&mut review, &args("review"));
        assert_eq!(review.sandbox, SandboxMode::ReadOnly);
        let mut implement = meta();
        narrow_meta_sandbox(&mut implement, &args("implement"));
        assert_eq!(implement.sandbox, SandboxMode::WorkspaceWrite);
        let mut read_only = meta();
        read_only.sandbox = SandboxMode::ReadOnly;
        narrow_meta_sandbox(&mut read_only, &args("implement"));
        assert_eq!(read_only.sandbox, SandboxMode::ReadOnly);
    }

    #[test]
    fn policy_rejects_invalid_scope_and_distribution() {
        for distribution in [
            json!({"workers":0,"parallelism":1}),
            json!({"workers":4,"parallelism":5}),
            json!({"workers":17,"parallelism":1}),
            json!({"workers":4}),
            json!({"workers":4,"parallelism":2,"extra":1}),
            json!({"workers":4.5,"parallelism":2}),
        ] {
            let mut value = args("review");
            value["distribution"] = distribution;
            assert!(validate_ultracode_args(&value).is_err());
        }
        for scope in [
            json!([]),
            json!(["../escape"]),
            json!(["/absolute"]),
            json!(["C:\\secret"]),
            json!(["src", 1]),
            json!(["src/.git/config"]),
        ] {
            let mut value = args("review");
            value["scope"] = scope;
            assert!(validate_ultracode_args(&value).is_err());
        }
        let mut valid = args("review");
        valid["scope"] = json!(["src", "."]);
        valid["distribution"] = json!({"workers":4,"parallelism":2});
        validate_ultracode_args(&valid).unwrap();
    }
}
