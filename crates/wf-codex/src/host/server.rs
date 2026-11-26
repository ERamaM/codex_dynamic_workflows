use super::{base, private_log};
use crate::{CodexBackend, process};
use std::{process::Stdio, time::Duration};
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
    let log = private_log(&request.log).map_err(|e| e.to_string())?;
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
        ()=cancel.cancelled()=>{server.terminate_and_reap(Duration::from_millis(150)).await.map_err(|e|e.to_string())?;Ok(None)},
    }
}
