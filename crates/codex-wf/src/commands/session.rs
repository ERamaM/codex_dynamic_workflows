use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use wf_core::{AgentBackend, HostRequest};
use wf_watch::SessionHost;
mod server;
pub use server::serve_server;
#[derive(Debug)]
pub struct SessionOptions {
    pub cwd: PathBuf,
    pub model: Option<String>,
    pub prompt: Option<String>,
    pub sandbox: String,
}
/// # Errors
/// Rejects an old or unrecognized CLI instead of guessing its session protocol.
pub fn require_host_version(output: &str) -> Result<(), String> {
    let version = super::install::minimum_version(output)?;
    if version < semver::Version::new(0, 167, 0) {
        return Err("codex-wf session requires native Codex 0.167.0 or newer; ordinary workflows support 0.166.0".into());
    }
    Ok(())
}
/// # Errors
/// Rejects invalid cwd/sandbox or native host failure; the host lease always ends with this call.
pub async fn run(
    root: &Path,
    home: &Path,
    options: SessionOptions,
    backend: Arc<dyn AgentBackend>,
) -> Result<(), String> {
    if !options.cwd.is_absolute()
        || !options.cwd.is_dir()
        || !matches!(options.sandbox.as_str(), "read-only" | "workspace-write")
    {
        return Err("existing absolute cwd and read-only/workspace-write sandbox required".into());
    }
    let socket_dir = tempfile::Builder::new()
        .prefix("codex-wf-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let socket = socket_dir.path().join("s.sock");
    private_socket_dir(socket_dir.path())?;
    let id = format!("session-{}", uuid::Uuid::new_v4().simple());
    let host = SessionHost::claim(root, &id, home, &socket)?;
    let result = backend
        .host(HostRequest {
            supervisor: std::env::current_exe().map_err(|e| e.to_string())?,
            root: root.into(),
            host_id: id,
            home: home.into(),
            socket,
            cwd: options.cwd,
            model: options.model,
            prompt: options.prompt,
            sandbox: options.sandbox,
            log: host.path().join("app-server.log"),
        })
        .await;
    drop(host);
    match result? {
        Some(0) => Ok(()),
        code => Err(format!("hosted frontend exited {code:?}")),
    }
}
fn private_socket_dir(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    #[cfg(windows)]
    {
        use windows_acl::{
            acl::{ACL, AceType},
            helper::{current_user, name_to_sid, sid_to_string, string_to_sid},
        };
        let path = path.to_str().ok_or("socket directory must be Unicode")?;
        let user = current_user().ok_or("cannot identify socket owner")?;
        let mut sid = name_to_sid(&user, None).map_err(|e| format!("socket owner SID: {e}"))?;
        let owner =
            sid_to_string(sid.as_mut_ptr().cast()).map_err(|e| format!("socket SID: {e}"))?;
        let mut acl = ACL::from_file_path(path, false).map_err(|e| format!("socket ACL: {e}"))?;
        acl.allow(sid.as_mut_ptr().cast(), true, 0x001f_01ff)
            .map_err(|e| format!("socket owner grant: {e}"))?;
        for entry in acl.all().map_err(|e| format!("socket ACL: {e}"))? {
            if entry.string_sid != owner {
                let mut sid =
                    string_to_sid(&entry.string_sid).map_err(|e| format!("socket SID: {e}"))?;
                acl.remove(sid.as_mut_ptr().cast(), None, None)
                    .map_err(|e| format!("socket ACL removal: {e}"))?;
            }
        }
        let entries = acl
            .all()
            .map_err(|e| format!("socket ACL verification: {e}"))?;
        if entries.is_empty()
            || entries
                .iter()
                .any(|e| e.string_sid != owner || e.entry_type != AceType::AccessAllow)
        {
            return Err("socket ACL is not owner-only".into());
        }
    }
    Ok(())
}
