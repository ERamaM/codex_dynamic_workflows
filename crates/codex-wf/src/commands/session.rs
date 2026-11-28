use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use wf_core::{HostAdminBackend, HostRequest};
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
    backend: Arc<dyn HostAdminBackend>,
) -> Result<(), String> {
    if !options.cwd.is_absolute()
        || !options.cwd.is_dir()
        || !matches!(options.sandbox.as_str(), "read-only" | "workspace-write")
    {
        return Err("existing absolute cwd and read-only/workspace-write sandbox required".into());
    }
    let (socket_dir, socket) = crate::control_transport::temporary_socket("codex-wf-", "s.sock")
        .map_err(|e| e.to_string())?;
    wf_codex::private_socket_dir(socket_dir.path())?;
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
