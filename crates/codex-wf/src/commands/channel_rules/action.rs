use crate::mcp::{RunWorkflowRequest, ValidatedWorkflow};
use serde_json::{Value, json};
use std::path::Path;
use wf_core::SandboxMode;

const ALLOWED_ACTION_FIELDS: [&str; 4] = ["workflow", "digest", "sandbox", "args"];
const MAX_WORKFLOW_BYTES: usize = 120;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ActionSpec {
    pub workflow: String,
    pub digest: String,
    pub sandbox: SandboxMode,
    pub args: Value,
}

#[derive(Debug)]
struct ResolvedWorkflow {
    name: String,
    digest: String,
}

impl ActionSpec {
    fn request(&self, project: &Path) -> RunWorkflowRequest {
        RunWorkflowRequest {
            name: Some(self.workflow.clone()),
            args: Some(self.args.clone()),
            cwd: Some(project.to_path_buf()),
            ..RunWorkflowRequest::default()
        }
    }

    #[must_use]
    pub(crate) fn to_json(&self) -> Value {
        json!({
            "workflow": self.workflow,
            "digest": self.digest,
            "sandbox": sandbox_name(self.sandbox),
            "args": self.args
        })
    }
}

pub(crate) fn parse_action(action: &Value) -> Result<ActionSpec, String> {
    let object = action
        .as_object()
        .ok_or_else(|| "action must be a JSON object".to_owned())?;
    for key in object.keys() {
        if !ALLOWED_ACTION_FIELDS.contains(&key.as_str()) {
            return Err(format!("action has unknown field: {key}"));
        }
    }
    let workflow = object
        .get("workflow")
        .and_then(Value::as_str)
        .ok_or_else(|| "action.workflow must be a string".to_owned())?;
    if workflow.is_empty()
        || workflow.len() > MAX_WORKFLOW_BYTES
        || workflow.trim().is_empty()
        || workflow.chars().any(char::is_control)
    {
        return Err("action.workflow is invalid".into());
    }
    let digest = object
        .get("digest")
        .and_then(Value::as_str)
        .ok_or_else(|| "action.digest must be a string".to_owned())?;
    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("action.digest must be a SHA-256 hex digest".into());
    }
    let sandbox = parse_sandbox(
        object
            .get("sandbox")
            .ok_or_else(|| "action.sandbox is required".to_owned())?,
    )?;
    let args = object
        .get("args")
        .ok_or_else(|| "action.args is required".to_owned())?
        .clone();
    Ok(ActionSpec {
        workflow: workflow.to_owned(),
        digest: digest.to_owned(),
        sandbox,
        args,
    })
}

fn parse_sandbox(value: &Value) -> Result<SandboxMode, String> {
    match value.as_str() {
        Some("read-only") => Ok(SandboxMode::ReadOnly),
        Some("workspace-write") => Ok(SandboxMode::WorkspaceWrite),
        Some(_) => Err("unsupported sandbox; use read-only or workspace-write".into()),
        None => Err("action.sandbox must be read-only or workspace-write".into()),
    }
}

#[must_use]
pub(crate) fn sandbox_name(sandbox: SandboxMode) -> &'static str {
    match sandbox {
        SandboxMode::ReadOnly => "read-only",
        SandboxMode::WorkspaceWrite => "workspace-write",
    }
}

pub(crate) fn validate_for_authorize(
    root: &Path,
    project: &Path,
    action: &Value,
) -> Result<ActionSpec, String> {
    let raw = parse_action(action)?;
    let (spec, _validated) = validate_and_inspect(root, project, &raw)?;
    Ok(spec)
}

pub(crate) fn validate_and_inspect(
    root: &Path,
    project: &Path,
    action: &ActionSpec,
) -> Result<(ActionSpec, ValidatedWorkflow), String> {
    if !project.is_absolute() || !project.is_dir() {
        return Err("project must be an existing absolute directory".into());
    }
    let resolved = resolve_workflow(root, project, action)?;
    let spec = ActionSpec {
        workflow: resolved.name,
        digest: resolved.digest,
        sandbox: action.sandbox,
        args: action.args.clone(),
    };
    let validated = crate::mcp::inspect_workflow(root, spec.request(project))?;
    if validated.source_digest() != spec.digest {
        return Err("workflow preview does not match the authorized digest".into());
    }
    // Re-read the registry after preview so a concurrent workflow edit cannot slip between checks.
    resolve_workflow(root, project, &spec)?;
    Ok((spec, validated))
}

fn resolve_workflow(
    root: &Path,
    project: &Path,
    action: &ActionSpec,
) -> Result<ResolvedWorkflow, String> {
    let saved = wf_store::Workflows::new(root.to_path_buf())
        .find(project)
        .map_err(|error| format!("workflow registry unavailable: {error}"))?
        .into_iter()
        .find(|candidate| candidate.name.eq_ignore_ascii_case(&action.workflow))
        .ok_or_else(|| format!("registered workflow not found: {}", action.workflow))?;
    let source = saved
        .source
        .read_text()
        .map_err(|error| format!("workflow source unreadable: {error}"))?;
    let actual_digest = crate::commands::digest(source.as_bytes());
    if !action.digest.eq_ignore_ascii_case(&actual_digest) {
        return Err("authorized workflow digest mismatch".into());
    }
    let typescript = saved
        .source
        .file_path()
        .and_then(Path::extension)
        .is_some_and(|extension| extension.eq_ignore_ascii_case("ts"));
    let mut parsed = wf_engine::parse_script_with_hint(&source, typescript)
        .map_err(|error| error.to_string())?;
    crate::workflow_policy::apply_invocation_policy(&mut parsed.meta, &action.args)?;
    if parsed.meta.sandbox != action.sandbox {
        return Err("workflow sandbox does not match the authorized sandbox".into());
    }
    Ok(ResolvedWorkflow {
        name: saved.name,
        digest: actual_digest,
    })
}
