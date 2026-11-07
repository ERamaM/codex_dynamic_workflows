use std::path::Path;
use wf_watch::{SessionHost, SessionRef};
pub(super) fn current(
    root: &Path,
    meta: rmcp::model::RequestMetaObject,
) -> Result<Option<SessionRef>, String> {
    let Some(host) = std::env::var_os("CODEX_WF_SESSION_HOST") else {
        return Ok(None);
    };
    let host = host.into_string().map_err(|_| "invalid host id")?;
    let value = serde_json::to_value(meta).map_err(|e| e.to_string())?;
    let thread = value
        .get("threadId")
        .and_then(serde_json::Value::as_str)
        .ok_or("Codex did not supply trusted _meta.threadId")?;
    if value
        .get("sessionId")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|id| id != thread)
    {
        return Err("Codex caller metadata disagrees".into());
    }
    if thread.is_empty()
        || thread.len() > 128
        || !thread
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("invalid calling thread id".into());
    }
    let session = SessionRef {
        thread_id: thread.into(),
        host_id: host,
    };
    if !SessionHost::is_alive(root, &session)? {
        return Err("hosted session has closed".into());
    }
    let home =
        std::env::var_os("CODEX_HOME").ok_or("explicit CODEX_HOME required for hosted MCP")?;
    if Path::new(&home).canonicalize().map_err(|e| e.to_string())?
        != SessionHost::endpoint(root, &session)?
            .home
            .canonicalize()
            .map_err(|e| e.to_string())?
    {
        return Err("host belongs to a different Codex home".into());
    }
    Ok(Some(session))
}
