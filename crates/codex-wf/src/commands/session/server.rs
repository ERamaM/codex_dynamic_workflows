use std::{path::Path, sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;
use wf_core::{HostAdminBackend, HostRequest};
use wf_watch::{SessionHost, SessionRef};
/// Supervise a dedicated server even when the launcher is killed abruptly.
/// # Errors
/// Reports an absent host, invalid endpoint or native process/cleanup failure.
pub async fn serve_server(
    root: &Path,
    id: &str,
    backend: Arc<dyn HostAdminBackend>,
) -> Result<(), String> {
    let session = SessionRef {
        thread_id: "host-guard".into(),
        host_id: id.into(),
    };
    if !SessionHost::is_alive(root, &session)? {
        return Err("launcher lease already closed".into());
    }
    let endpoint = SessionHost::endpoint(root, &session)?;
    let directory = root.join("sessions").join(id);
    let stop = directory.join("stop");
    if stop.try_exists().map_err(|e| e.to_string())? {
        return Err("host already stopped".into());
    }
    let request = HostRequest {
        supervisor: std::env::current_exe().map_err(|e| e.to_string())?,
        root: root.into(),
        host_id: id.into(),
        home: endpoint.home,
        socket: endpoint.socket,
        cwd: std::env::current_dir().map_err(|e| e.to_string())?,
        model: None,
        prompt: None,
        sandbox: "read-only".into(),
        log: directory.join("app-server.log"),
    };
    let cancel = CancellationToken::new();
    let _guard = cancel.clone().drop_guard();
    let server = backend.host_server(request, cancel.clone());
    let owner_ended = async {
        loop {
            if stop.try_exists().map_err(|e| e.to_string())?
                || !SessionHost::is_alive(root, &session)?
            {
                return Ok::<(), String>(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::pin!(server);
    tokio::pin!(owner_ended);
    let code = tokio::select! {result=&mut server=>result?, result=owner_ended=>{cancel.cancel();let code=server.await?;result?;code}};
    if code.is_none() || code == Some(0) {
        Ok(())
    } else {
        Err(format!("dedicated app-server exited {code:?}"))
    }
}
