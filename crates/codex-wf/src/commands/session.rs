use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use wf_core::{HostAdminBackend, HostRequest};
use wf_watch::{SessionHost, SessionRef};
mod channels;
mod server;
pub use channels::{
    channel_destination, channel_project, deliver_channel_summary, record_session_project,
    register_channel_target,
};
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
    let project = options
        .cwd
        .canonicalize()
        .map_err(|error| format!("cannot canonicalize session project: {error}"))?;
    let (socket_dir, socket) = crate::control_transport::temporary_socket("codex-wf-", "s.sock")
        .map_err(|e| e.to_string())?;
    wf_codex::private_socket_dir(socket_dir.path())?;
    let id = format!("session-{}", uuid::Uuid::new_v4().simple());
    let host = SessionHost::claim(root, &id, home, &socket)?;
    let host_session = SessionRef {
        thread_id: "host-guard".into(),
        host_id: id.clone(),
    };
    if let Err(error) = record_session_project(root, &host_session, &project) {
        drop(host);
        return Err(error);
    }
    let supervisor = std::env::current_exe().map_err(|e| e.to_string())?;
    let cancel = CancellationToken::new();
    let mut worker = tokio::spawn(channels::run_delivery_loop(
        root.to_path_buf(),
        id.clone(),
        backend.clone(),
        cancel.clone(),
    ));
    let result = backend
        .host(HostRequest {
            supervisor,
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
    cancel.cancel();
    if tokio::time::timeout(Duration::from_millis(500), &mut worker)
        .await
        .is_err()
    {
        worker.abort();
        let _ = worker.await;
    }
    drop(host);
    match result? {
        Some(0) => Ok(()),
        code => Err(format!("hosted frontend exited {code:?}")),
    }
}
