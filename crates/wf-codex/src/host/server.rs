use super::base;
use crate::{CodexBackend, process};
use std::{fs::OpenOptions, process::Stdio};
use tokio_util::sync::CancellationToken;
use wf_core::HostRequest;
pub(crate) async fn run(
    cfg: &CodexBackend,
    request: HostRequest,
    cancel: CancellationToken,
) -> Result<Option<i32>, String> {
    if !request.home.is_absolute() || !request.socket.is_absolute() || !request.cwd.is_dir() {
        return Err("absolute home/socket and existing cwd required".into());
    }
    let log = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&request.log)
        .map_err(|e| e.to_string())?;
    let mut command = base(cfg, &request);
    command
        .args([
            "app-server",
            "--listen",
            &format!("unix://{}", request.socket.display()),
        ])
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    let mut server = process::spawn_command(command).map_err(|e| e.to_string())?;
    tokio::select! {
        code=server.child.wait()=>{server.active=false;code.map(|status|status.code()).map_err(|e|e.to_string())},
        ()=cancel.cancelled()=>{server.child.start_kill().map_err(|e|e.to_string())?;server.child.wait().await.map_err(|e|e.to_string())?;server.active=false;Ok(None)},
    }
}
