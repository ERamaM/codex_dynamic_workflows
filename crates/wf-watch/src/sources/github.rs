use super::{
    GITHUB_ACTIONS_KIND, GITHUB_PULL_REQUEST_KIND, MAX_TEXT_BYTES, build_event, optional_text,
    parse_timestamp_ms, sanitize_text, stable_event_id, validate_source_id,
};
use serde_json::{Map, Value};

/// Maximum GitHub API response body accepted from the injected transport.
pub const MAX_GITHUB_RESPONSE_BYTES: usize = 256 * 1024;
const MAX_GITHUB_EVENTS: usize = 50;
const MAX_REPOSITORY_BYTES: usize = 200;
const MAX_REQUEST_PATH_BYTES: usize = 512;

/// Bounded authenticated-GET request built by the adapters.
///
/// `path` is always a relative API path with a validated repository slug.
/// The injected transport adds authentication and refuses unexpected hosts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubRequest {
    pub path: String,
}

/// Bounded response returned by the injected GitHub transport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Injected authenticated transport for GitHub REST reads.
///
/// Implementations own credentials, add authorization headers out of band and
/// must never include secrets in URLs or returned error text. The adapter
/// treats transport errors as opaque so secrets cannot leak through logs.
pub trait GitHubTransport: Send + Sync {
    /// Perform one authenticated GET for a validated relative API path.
    ///
    /// # Errors
    /// Returns a transport failure; details are not echoed by the adapters.
    fn get(&self, request: &GitHubRequest) -> Result<GitHubResponse, String>;
}

/// Poll recent GitHub Actions runs and return deterministic
/// `github.actions` events (bounded to 50 runs per call).
///
/// # Errors
/// Rejects invalid identifiers/repository slugs, transport failures, non-200
/// statuses, oversized responses and malformed API documents.
pub fn poll_actions(
    transport: &dyn GitHubTransport,
    source_id: &str,
    repository: &str,
    now_ms: u64,
) -> Result<Vec<Value>, String> {
    validate_source_id(source_id)?;
    validate_repository(repository)?;
    let path = format!("/repos/{repository}/actions/runs?per_page={MAX_GITHUB_EVENTS}");
    let document = request_json(transport, &path)?;
    let runs = document
        .get("workflow_runs")
        .and_then(Value::as_array)
        .ok_or_else(|| "github actions response missing workflow_runs".to_string())?;
    Ok(runs
        .iter()
        .take(MAX_GITHUB_EVENTS)
        .filter_map(|run| actions_event(source_id, repository, run, None, now_ms).ok())
        .collect())
}

/// Poll open pull requests and return deterministic `github.pull_request`
/// events (bounded to 50 items per call).
///
/// Pull request bodies are intentionally ignored; only allowlisted metadata is
/// retained, truncated and JSON-escaped. Instruction-like text in titles is
/// untrusted data only.
///
/// # Errors
/// Rejects invalid identifiers/repository slugs, transport failures, non-200
/// statuses, oversized responses and malformed API documents.
pub fn poll_pull_requests(
    transport: &dyn GitHubTransport,
    source_id: &str,
    repository: &str,
    now_ms: u64,
) -> Result<Vec<Value>, String> {
    validate_source_id(source_id)?;
    validate_repository(repository)?;
    let path = format!("/repos/{repository}/pulls?state=open&per_page={MAX_GITHUB_EVENTS}");
    let document = request_json(transport, &path)?;
    let items = document
        .as_array()
        .ok_or_else(|| "github pull requests response must be an array".to_string())?;
    Ok(items
        .iter()
        .take(MAX_GITHUB_EVENTS)
        .filter_map(|pr| {
            let number = pr.get("number").and_then(Value::as_u64)?;
            pull_request_event(source_id, repository, number, pr, None, now_ms).ok()
        })
        .collect())
}

/// Poll one pull request by number and return its `github.pull_request` event.
///
/// # Errors
/// Rejects invalid identifiers/repository slugs/numbers, transport failures,
/// non-200 statuses, oversized responses and malformed API documents.
pub fn poll_pull_request(
    transport: &dyn GitHubTransport,
    source_id: &str,
    repository: &str,
    number: u64,
    now_ms: u64,
) -> Result<Value, String> {
    validate_source_id(source_id)?;
    validate_repository(repository)?;
    if number == 0 {
        return Err("pull request number must be positive".into());
    }
    let path = format!("/repos/{repository}/pulls/{number}");
    let document = request_json(transport, &path)?;
    if !document.is_object() {
        return Err("github pull request response must be an object".into());
    }
    pull_request_event(source_id, repository, number, &document, None, now_ms)
}

pub(crate) fn validate_repository(repository: &str) -> Result<(), String> {
    if repository.is_empty() || repository.len() > MAX_REPOSITORY_BYTES {
        return Err("invalid github repository slug".into());
    }
    let Some((owner, name)) = repository.split_once('/') else {
        return Err("github repository must be owner/name".into());
    };
    if owner.is_empty() || name.is_empty() || name.contains('/') {
        return Err("github repository must be owner/name".into());
    }
    for part in [owner, name] {
        if part == "." || part == ".." || part.len() > 100 {
            return Err("invalid github repository slug".into());
        }
        if !part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return Err("invalid github repository slug".into());
        }
    }
    Ok(())
}

fn request_json(transport: &dyn GitHubTransport, path: &str) -> Result<Value, String> {
    if !path.starts_with('/')
        || path.len() > MAX_REQUEST_PATH_BYTES
        || path.bytes().any(|b| !b.is_ascii_graphic())
    {
        return Err("invalid github API path".into());
    }
    let response = transport
        .get(&GitHubRequest {
            path: path.to_owned(),
        })
        .map_err(|_| "github transport request failed".to_string())?;
    if response.status != 200 {
        let status = response.status;
        return Err(format!("github API returned status {status}"));
    }
    if response.body.len() > MAX_GITHUB_RESPONSE_BYTES {
        return Err("github API response exceeds 256 KiB limit".into());
    }
    serde_json::from_slice(&response.body)
        .map_err(|_| "github API response is not valid JSON".to_string())
}

#[derive(Debug)]
struct ActionsFields {
    name: String,
    display_title: String,
    status: String,
    conclusion: Option<String>,
    head_sha: String,
    branch: String,
    action: Option<String>,
    attempt: u64,
}

pub(crate) fn actions_event(
    source_id: &str,
    repository: &str,
    run: &Value,
    action: Option<&str>,
    now_ms: u64,
) -> Result<Value, String> {
    validate_source_id(source_id)?;
    validate_repository(repository)?;
    let object = run
        .as_object()
        .ok_or_else(|| "workflow run must be an object".to_string())?;
    let run_id = object
        .get("id")
        .and_then(Value::as_u64)
        .filter(|id| *id > 0)
        .ok_or_else(|| "workflow run missing id".to_string())?;
    let subject = format!("{repository}#{run_id}");
    let fields = actions_fields(object, action);
    let updated_raw = sanitize_text(
        object
            .get("updated_at")
            .and_then(Value::as_str)
            .unwrap_or(""),
        64,
    );
    let material = format!(
        "{repository}\n{run_id}\n{}\n{}\n{}\n{}\n{}\n{updated_raw}",
        fields.attempt,
        fields.action.as_deref().unwrap_or(""),
        fields.status,
        fields.conclusion.as_deref().unwrap_or(""),
        fields.head_sha,
    );
    let event_id = stable_event_id(GITHUB_ACTIONS_KIND, &subject, &material);
    let occurred_at = parse_timestamp_ms(
        object
            .get("updated_at")
            .or_else(|| object.get("created_at")),
        now_ms,
    );
    let mut payload = Map::new();
    payload.insert("repository".into(), Value::String(repository.into()));
    payload.insert("runId".into(), Value::from(run_id));
    if let Some(number) = object.get("run_number").and_then(Value::as_u64) {
        payload.insert("runNumber".into(), Value::from(number));
    }
    insert_actions_payload(&mut payload, &fields, object);
    build_event(
        source_id,
        &event_id,
        occurred_at,
        GITHUB_ACTIONS_KIND,
        &subject,
        Some(Value::Object(payload)),
    )
}

fn actions_fields(object: &Map<String, Value>, action: Option<&str>) -> ActionsFields {
    let name = sanitize_text(
        object.get("name").and_then(Value::as_str).unwrap_or(""),
        256,
    );
    let display_title =
        optional_text(object.get("display_title"), MAX_TEXT_BYTES).unwrap_or_else(|| name.clone());
    ActionsFields {
        display_title,
        status: sanitize_text(
            object.get("status").and_then(Value::as_str).unwrap_or(""),
            64,
        ),
        conclusion: optional_text(object.get("conclusion"), 64),
        head_sha: optional_text(object.get("head_sha"), 64).unwrap_or_default(),
        branch: optional_text(object.get("head_branch"), 128).unwrap_or_default(),
        action: action.map(|value| sanitize_text(value, 64)),
        attempt: object
            .get("run_attempt")
            .and_then(Value::as_u64)
            .unwrap_or(1),
        name,
    }
}

fn insert_actions_payload(
    payload: &mut Map<String, Value>,
    fields: &ActionsFields,
    object: &Map<String, Value>,
) {
    payload.insert("runAttempt".into(), Value::from(fields.attempt));
    payload.insert("name".into(), Value::String(fields.name.clone()));
    payload.insert(
        "displayTitle".into(),
        Value::String(fields.display_title.clone()),
    );
    payload.insert("status".into(), Value::String(fields.status.clone()));
    if let Some(conclusion) = &fields.conclusion {
        payload.insert("conclusion".into(), Value::String(conclusion.clone()));
    }
    if !fields.branch.is_empty() {
        payload.insert("branch".into(), Value::String(fields.branch.clone()));
    }
    if !fields.head_sha.is_empty() {
        payload.insert("sha".into(), Value::String(fields.head_sha.clone()));
    }
    if let Some(action) = &fields.action {
        payload.insert("action".into(), Value::String(action.clone()));
    }
    if let Some(url) = bounded_url(object.get("html_url")) {
        payload.insert("url".into(), Value::String(url));
    }
}

#[derive(Debug)]
struct PullFields {
    title: String,
    state: String,
    draft: bool,
    merged: bool,
    head_sha: String,
    head_ref: String,
    base_ref: String,
    author: String,
    action: Option<String>,
}

pub(crate) fn pull_request_event(
    source_id: &str,
    repository: &str,
    number: u64,
    pr: &Value,
    action: Option<&str>,
    now_ms: u64,
) -> Result<Value, String> {
    validate_source_id(source_id)?;
    validate_repository(repository)?;
    if number == 0 {
        return Err("pull request number must be positive".into());
    }
    let object = pr
        .as_object()
        .ok_or_else(|| "pull request must be an object".to_string())?;
    let subject = format!("{repository}#{number}");
    let fields = pull_fields(object, action);
    let updated_raw = sanitize_text(
        object
            .get("updated_at")
            .and_then(Value::as_str)
            .unwrap_or(""),
        64,
    );
    let material = format!(
        "{repository}\n{number}\n{}\n{}\n{}\n{}\n{}\n{updated_raw}",
        fields.action.as_deref().unwrap_or(""),
        fields.state,
        fields.draft,
        fields.merged,
        fields.head_sha,
    );
    let event_id = stable_event_id(GITHUB_PULL_REQUEST_KIND, &subject, &material);
    let occurred_at = parse_timestamp_ms(
        object
            .get("updated_at")
            .or_else(|| object.get("created_at")),
        now_ms,
    );
    let mut payload = Map::new();
    payload.insert("repository".into(), Value::String(repository.into()));
    payload.insert("number".into(), Value::from(number));
    insert_pull_payload(&mut payload, &fields, object);
    build_event(
        source_id,
        &event_id,
        occurred_at,
        GITHUB_PULL_REQUEST_KIND,
        &subject,
        Some(Value::Object(payload)),
    )
}

fn pull_fields(object: &Map<String, Value>, action: Option<&str>) -> PullFields {
    let head = object.get("head");
    let base = object.get("base");
    PullFields {
        title: sanitize_text(
            object.get("title").and_then(Value::as_str).unwrap_or(""),
            MAX_TEXT_BYTES,
        ),
        state: sanitize_text(
            object.get("state").and_then(Value::as_str).unwrap_or(""),
            32,
        ),
        draft: object
            .get("draft")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        merged: object
            .get("merged")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| {
                object
                    .get("merged_at")
                    .is_some_and(|value| !value.is_null())
            }),
        head_sha: optional_text(head.and_then(|value| value.get("sha")), 64).unwrap_or_default(),
        head_ref: optional_text(head.and_then(|value| value.get("ref")), 128).unwrap_or_default(),
        base_ref: optional_text(base.and_then(|value| value.get("ref")), 128).unwrap_or_default(),
        author: optional_text(object.get("user").and_then(|value| value.get("login")), 64)
            .unwrap_or_default(),
        action: action.map(|value| sanitize_text(value, 64)),
    }
}

fn insert_pull_payload(
    payload: &mut Map<String, Value>,
    fields: &PullFields,
    object: &Map<String, Value>,
) {
    payload.insert("title".into(), Value::String(fields.title.clone()));
    payload.insert("state".into(), Value::String(fields.state.clone()));
    payload.insert("draft".into(), Value::Bool(fields.draft));
    payload.insert("merged".into(), Value::Bool(fields.merged));
    if !fields.author.is_empty() {
        payload.insert("author".into(), Value::String(fields.author.clone()));
    }
    if !fields.head_ref.is_empty() {
        payload.insert("headRef".into(), Value::String(fields.head_ref.clone()));
    }
    if !fields.head_sha.is_empty() {
        payload.insert("headSha".into(), Value::String(fields.head_sha.clone()));
    }
    if !fields.base_ref.is_empty() {
        payload.insert("baseRef".into(), Value::String(fields.base_ref.clone()));
    }
    if let Some(action) = &fields.action {
        payload.insert("action".into(), Value::String(action.clone()));
    }
    if let Some(url) = bounded_url(object.get("html_url")) {
        payload.insert("url".into(), Value::String(url));
    }
}

fn bounded_url(value: Option<&Value>) -> Option<String> {
    let raw = value?.as_str()?;
    if !raw.starts_with("https://") || raw.len() > 512 {
        return None;
    }
    let cleaned = sanitize_text(raw, 512);
    Some(cleaned)
}
