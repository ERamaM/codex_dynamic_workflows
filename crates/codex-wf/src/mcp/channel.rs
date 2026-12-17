//! Strict caller-bound, notify-only channel MCP tools. No ingest or rule execution here.
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};
use wf_watch::SessionRef;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ChannelCreateRequest {
    pub id: String,
    #[serde(rename = "sourceId", alias = "source_id")]
    pub source_id: String,
    pub kinds: Vec<String>,
    #[serde(default)]
    pub filter: Option<String>,
    #[serde(rename = "expiresAt", alias = "expires_at")]
    pub expires_at: u64,
    #[serde(default)]
    pub action: Option<Value>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ChannelIdRequest {
    pub id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ChannelPendingRequest {
    #[serde(default)]
    pub cursor: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ChannelAckRequest {
    pub cursor: u64,
}

#[derive(Debug)]
pub(super) struct ChannelCaller {
    owner: String,
    project: PathBuf,
    session: String,
}

fn now_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(u64::MAX)
}

fn validate_notify_only(action: &Value) -> Result<(), String> {
    if action.is_null() || action == "notify" {
        return Ok(());
    }
    let Some(object) = action.as_object() else {
        return Err("MCP channel subscriptions are notify-only".into());
    };
    let valid = !object.is_empty()
        && object.iter().all(|(key, value)| {
            matches!(key.as_str(), "type" | "kind" | "action" | "mode")
                && value.as_str() == Some("notify")
        });
    if valid {
        Ok(())
    } else {
        Err("MCP channel subscriptions are notify-only; automation rules require an explicit CLI request".into())
    }
}

fn create_request(request: ChannelCreateRequest) -> Result<Value, String> {
    if request.kinds.is_empty() {
        return Err("channel subscription requires at least one kind".into());
    }
    let mut object = serde_json::Map::new();
    object.insert("op".into(), json!("create"));
    object.insert("id".into(), json!(request.id));
    object.insert("sourceId".into(), json!(request.source_id));
    object.insert("kinds".into(), json!(request.kinds));
    object.insert("expiresAt".into(), json!(request.expires_at));
    if let Some(filter) = request.filter {
        object.insert("filter".into(), json!(filter));
    }
    if let Some(action) = request.action {
        validate_notify_only(&action)?;
        if !action.is_null() {
            object.insert("action".into(), action);
        }
    }
    Ok(Value::Object(object))
}

impl ChannelCaller {
    /// Verify session, project and destination against host state, never payload.
    /// # Errors
    /// Rejects closed hosts, mismatched working directories and persistence failures.
    pub(super) fn resolve(root: &Path, session: &SessionRef) -> Result<Self, String> {
        let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
        let project = crate::commands::session::channel_project(root, session, &cwd)?;
        crate::commands::session::register_channel_target(root, session, &project)?;
        let (owner, destination) = crate::commands::session::channel_destination(session)?;
        Ok(Self {
            owner,
            project,
            session: destination,
        })
    }

    fn dispatch(&self, root: &Path, request: &Value) -> Result<Value, String> {
        wf_watch::channels::dispatch(
            root,
            &self.owner,
            &self.project,
            &self.session,
            request,
            now_ms(),
        )
    }

    pub(super) fn create(
        &self,
        root: &Path,
        request: ChannelCreateRequest,
    ) -> Result<Value, String> {
        let request = create_request(request)?;
        self.dispatch(root, &request)
    }

    pub(super) fn list(&self, root: &Path) -> Result<Value, String> {
        self.dispatch(root, &json!({"op":"list"}))
    }

    pub(super) fn simple(
        &self,
        root: &Path,
        op: &str,
        request: &ChannelIdRequest,
    ) -> Result<Value, String> {
        self.dispatch(root, &json!({"op":op,"id":request.id}))
    }

    pub(super) fn pending(
        &self,
        root: &Path,
        request: &ChannelPendingRequest,
    ) -> Result<Value, String> {
        let mut value = json!({"op":"pending"});
        if let Some(cursor) = request.cursor
            && let Some(object) = value.as_object_mut()
        {
            object.insert("cursor".into(), json!(cursor));
        }
        self.dispatch(root, &value)
    }

    pub(super) fn ack(&self, root: &Path, request: &ChannelAckRequest) -> Result<Value, String> {
        self.dispatch(root, &json!({"op":"ack","cursor":request.cursor}))
    }
}
