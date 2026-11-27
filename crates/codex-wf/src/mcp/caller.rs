use std::path::Path;
use wf_watch::{SessionHost, SessionRef};
pub(super) fn hosted(root: &Path, thread: Option<&str>) -> Result<Option<SessionRef>, String> {
    let Some(host) = std::env::var_os("CODEX_WF_SESSION_HOST").filter(|host| !host.is_empty())
    else {
        return Ok(None);
    };
    let host = host.into_string().map_err(|_| "invalid host id")?;
    let thread = thread.ok_or("Codex did not supply trusted _meta.threadId")?;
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

pub(super) fn thread_id(meta: rmcp::model::RequestMetaObject) -> Result<Option<String>, String> {
    let value = serde_json::to_value(meta).map_err(|e| e.to_string())?;
    let Some(thread) = value.get("threadId") else {
        return Ok(None);
    };
    let thread = thread.as_str().ok_or("invalid calling thread id")?;
    if value
        .get("sessionId")
        .is_some_and(|id| id.as_str() != Some(thread))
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
    Ok(Some(thread.into()))
}

pub(super) fn direct_home(root: &Path) -> Result<std::path::PathBuf, String> {
    let home = crate::commands::InstallPaths::current(root.into())?.codex_home;
    match wf_store::canonicalize_display(&home) {
        Ok(path) => Ok(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // A fresh Codex home can be configured before its first use.
            wf_store::refuse_links(&home).map_err(|error| error.to_string())?;
            std::path::absolute(home).map_err(|error| error.to_string())
        }
        Err(error) => Err(format!("cannot resolve caller Codex home: {error}")),
    }
}
