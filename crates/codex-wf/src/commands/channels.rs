//! Explicit CLI channel subscriptions, bounded adapter wiring and rule dispatch.
use crate::cli::{
    ChannelAuthorizeRuleOptions, ChannelCreateOptions, ChannelCursorOptions,
    ChannelPollFileOptions, ChannelSubscriptionOptions, ChannelTriggerOptions, ChannelsCommand,
};
use crate::commands::channel_rules;
use serde_json::{Map, Value, json};
use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Stable local owner used by explicit CLI channel commands.
pub const CLI_OWNER: &str = "cli";
/// Stable local session used by explicit CLI channel commands.
pub const CLI_SESSION: &str = "local";

/// # Errors
/// Reports invalid project paths, request fields, rule validation or channel storage failures.
pub fn execute_current(
    root: &Path,
    project: Option<&Path>,
    command: &ChannelsCommand,
) -> Result<Value, String> {
    execute(root, project, command, now_ms()?)
}

/// # Errors
/// Reports invalid project paths, request fields, rule validation or channel storage failures.
pub fn execute(
    root: &Path,
    project: Option<&Path>,
    command: &ChannelsCommand,
    now_ms: u64,
) -> Result<Value, String> {
    let project = canonical_project(project)?;
    match command {
        ChannelsCommand::Create(options) => {
            let request = create_request(options)?;
            dispatch(root, &project, &request, now_ms)
        }
        ChannelsCommand::List => dispatch(root, &project, &json!({"op":"list"}), now_ms),
        ChannelsCommand::Pause { id } => {
            dispatch(root, &project, &json!({"op":"pause","id":id}), now_ms)
        }
        ChannelsCommand::Resume { id } => {
            dispatch(root, &project, &json!({"op":"resume","id":id}), now_ms)
        }
        ChannelsCommand::Delete { id } => {
            dispatch(root, &project, &json!({"op":"delete","id":id}), now_ms)
        }
        ChannelsCommand::Pending(options) => {
            dispatch(root, &project, &cursor_request("pending", options), now_ms)
        }
        ChannelsCommand::Ack(options) => {
            let cursor = required_cursor(options)?;
            dispatch(root, &project, &json!({"op":"ack","cursor":cursor}), now_ms)
        }
        ChannelsCommand::Failures(options) => {
            let mut failed = dispatch(root, &project, &json!({"op":"failures"}), now_ms)?;
            if let Some(cursor) = selected_cursor(options) {
                for key in ["events", "failures"] {
                    if let Some(events) = failed[key].as_array_mut() {
                        events.retain(|v| v["cursor"].as_u64().is_some_and(|id| id > cursor));
                    }
                }
            }
            Ok(failed)
        }
        ChannelsCommand::Replay(options) => {
            let cursor = required_cursor(options)?;
            dispatch(
                root,
                &project,
                &json!({"op":"replay","cursor":cursor}),
                now_ms,
            )
        }
        ChannelsCommand::PollFile(options) => poll_file(root, &project, options, now_ms),
        ChannelsCommand::AuthorizeRule(options) => {
            let request = authorize_request(options)?;
            channel_rules::authorize(root, CLI_OWNER, &project, CLI_SESSION, &request, now_ms)
        }
        ChannelsCommand::Trigger(options) => trigger(root, &project, options, now_ms),
    }
}

fn now_ms() -> Result<u64, String> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("system clock is before UTC epoch: {error}"))?
        .as_millis();
    u64::try_from(millis).map_err(|_| "system clock exceeds UTC milliseconds".into())
}

fn canonical_project(project: Option<&Path>) -> Result<PathBuf, String> {
    let path = match project {
        Some(path) if !path.is_absolute() => {
            return Err("project must be an absolute canonical repository path".into());
        }
        Some(path) => path.to_path_buf(),
        None => std::env::current_dir().map_err(|error| error.to_string())?,
    };
    let canonical = wf_store::canonicalize_display(&path)
        .map_err(|error| format!("cannot canonicalize project repository: {error}"))?;
    if !canonical.is_dir() {
        return Err("project must be an existing canonical repository directory".into());
    }
    Ok(canonical)
}

fn dispatch(root: &Path, project: &Path, request: &Value, now_ms: u64) -> Result<Value, String> {
    wf_watch::channels::dispatch(root, CLI_OWNER, project, CLI_SESSION, request, now_ms)
}

fn subscription_fields(options: &ChannelSubscriptionOptions) -> Map<String, Value> {
    let mut fields = Map::new();
    fields.insert("op".into(), Value::String("create".into()));
    fields.insert("id".into(), Value::String(options.id.clone()));
    fields.insert("sourceId".into(), Value::String(options.source_id.clone()));
    fields.insert("kinds".into(), json!(options.kinds));
    if let Some(filter) = &options.filter {
        fields.insert("filter".into(), Value::String(filter.clone()));
    }
    fields.insert("expiresAt".into(), json!(options.expires_at));
    fields
}

fn notify_action(raw: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed == "notify" {
        return Ok(());
    }
    if let Ok(Value::String(value)) = serde_json::from_str::<Value>(trimmed)
        && value == "notify"
    {
        return Ok(());
    }
    Err("channel create only supports notify; use authorize-rule for workflows".into())
}

fn create_request(options: &ChannelCreateOptions) -> Result<Value, String> {
    notify_action(&options.action)?;
    Ok(Value::Object(subscription_fields(&options.subscription)))
}

fn authorize_request(options: &ChannelAuthorizeRuleOptions) -> Result<Value, String> {
    let args: Value = serde_json::from_str(&options.args)
        .map_err(|error| format!("invalid --args JSON for rule action: {error}"))?;
    let sandbox = options.sandbox.to_ascii_lowercase();
    if sandbox.contains("danger-full-access") || sandbox.contains("dangerously-bypass") {
        return Err("authorize-rule refuses dangerous sandbox settings".into());
    }
    let mut fields = subscription_fields(&options.subscription);
    fields.insert(
        "action".into(),
        json!({
            "workflow": options.workflow,
            "digest": options.digest,
            "sandbox": options.sandbox,
            "args": args,
        }),
    );
    Ok(Value::Object(fields))
}

fn selected_cursor(options: &ChannelCursorOptions) -> Option<u64> {
    options.cursor.or(options.positional)
}

fn required_cursor(options: &ChannelCursorOptions) -> Result<u64, String> {
    selected_cursor(options).ok_or_else(|| "channel cursor is required".into())
}

fn cursor_request(op: &str, options: &ChannelCursorOptions) -> Value {
    let mut request = Map::new();
    request.insert("op".into(), Value::String(op.into()));
    if let Some(cursor) = selected_cursor(options) {
        request.insert("cursor".into(), json!(cursor));
    }
    Value::Object(request)
}

fn poll_file_args(options: &ChannelPollFileOptions) -> Result<(&str, &str), String> {
    match (
        options.source_id.as_deref(),
        options.relative.as_deref(),
        options.positional.as_slice(),
    ) {
        (Some(source_id), Some(relative), []) => Ok((source_id, relative)),
        (None, None, [source_id, relative]) => Ok((source_id.as_str(), relative.as_str())),
        _ => Err("poll-file requires --source-id and --relative or SOURCE_ID RELATIVE".into()),
    }
}

fn poll_file(
    root: &Path,
    project: &Path,
    options: &ChannelPollFileOptions,
    now_ms: u64,
) -> Result<Value, String> {
    let (source_id, relative) = poll_file_args(options)?;
    let event = wf_watch::sources::poll_file(project, source_id, relative, now_ms)?;
    dispatch(root, project, &json!({"op":"ingest","event":event}), now_ms)
}

fn trigger(
    root: &Path,
    project: &Path,
    options: &ChannelTriggerOptions,
    now_ms: u64,
) -> Result<Value, String> {
    let cursor = required_cursor(&options.cursor)?;
    let request = json!({"id": options.id, "cursor": cursor});
    channel_rules::trigger(root, CLI_OWNER, project, CLI_SESSION, &request, now_ms)
}
