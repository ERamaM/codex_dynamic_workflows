use crate::control_transport::{self, Listener, Stream};
use crate::runner::RunnerState;
use serde_json::Value;
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
pub use wf_core::ControlCommand;
use wf_engine::Scheduler;
use wf_store::RunDir;

/// # Errors
/// Refuses unprotected listeners and reports unavailable local IPC.
pub(crate) fn listen(dir: &RunDir) -> Result<(Listener, String), String> {
    let endpoint = if cfg!(windows) {
        format!(r"\\.\pipe\codex-wf-{}", uuid::Uuid::new_v4())
    } else {
        let ipc = dir
            .path()
            .parent()
            .and_then(Path::parent)
            .ok_or("invalid run path")?
            .join("ipc");
        std::fs::create_dir_all(&ipc).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&ipc, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| e.to_string())?;
        }
        ipc.join(format!("{}.sock", uuid::Uuid::new_v4()))
            .to_str()
            .ok_or("IPC path must be UTF-8")?
            .into()
    };
    #[cfg(unix)]
    if endpoint.len() >= 100 {
        // Unix sockaddr paths are much shorter than ordinary filesystem paths.
        // Keep state where requested and put only the private socket in a short directory.
        return Listener::bind_temporary()
            .map_err(|error| format!("cannot create private control channel: {error}"));
    }
    let listener = Listener::bind(endpoint.clone())
        .map_err(|e| format!("cannot create private control channel: {e}"))?;
    Ok((listener, endpoint))
}

async fn read_line(stream: impl tokio::io::AsyncRead + Unpin) -> Result<String, String> {
    let mut line = String::new();
    let mut reader = BufReader::new(stream.take(64 * 1024));
    reader
        .read_line(&mut line)
        .await
        .map_err(|e| e.to_string())?;
    if !line.ends_with('\n') {
        return Err("control message incomplete or exceeds 64 KiB limit".into());
    }
    Ok(line)
}

/// # Errors
/// Reports a disconnected runner, rejected command or five second timeout.
pub async fn send(dir: &RunDir, command: &ControlCommand) -> Result<Value, String> {
    tokio::time::timeout(Duration::from_secs(5), async {
        let state = crate::runner::status(dir)?;
        let endpoint = state
            .endpoint
            .ok_or("runner is not alive; control unavailable")?;
        let mut stream = control_transport::connect(&endpoint)
            .await
            .map_err(|e| e.to_string())?;
        let mut bytes = serde_json::to_vec(command).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        stream.write_all(&bytes).await.map_err(|e| e.to_string())?;
        let value: Value =
            serde_json::from_str(&read_line(&mut stream).await?).map_err(|e| e.to_string())?;
        if let Some(error) = value.get("error").and_then(Value::as_str) {
            return Err(error.into());
        }
        Ok(value)
    })
    .await
    .map_err(|_| "control request timed out after 5 seconds".to_owned())?
}

async fn handle(
    mut stream: Stream,
    dir: RunDir,
    scheduler: Arc<Scheduler>,
    state: Arc<Mutex<RunnerState>>,
) -> Result<(), String> {
    let result = async {
        let command: ControlCommand =
            serde_json::from_str(&read_line(&mut stream).await?).map_err(|e| e.to_string())?;
        match command {
            ControlCommand::Pause => scheduler.pause(),
            ControlCommand::Continue => scheduler.continue_run(),
            ControlCommand::Stop => scheduler.stop(),
            ControlCommand::StopAgent { id } => scheduler.stop_agent(&id)?,
            ControlCommand::RestartAgent { id } => scheduler.restart_agent(&id)?,
            ControlCommand::Status => {}
        }
        let mut state = state.lock().map_err(|_| "state lock poisoned")?;
        state.paused = scheduler.is_paused();
        state.status = if state.paused { "paused" } else { "running" }.into();
        state.save(&dir)?;
        serde_json::to_value(&*state).map_err(|e| e.to_string())
    }
    .await;
    let value = result.unwrap_or_else(|error| serde_json::json!({"error":error}));
    let mut bytes = serde_json::to_vec(&value).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    stream.write_all(&bytes).await.map_err(|e| e.to_string())
}

pub(crate) async fn serve(
    mut listener: Listener,
    dir: RunDir,
    scheduler: Arc<Scheduler>,
    state: Arc<Mutex<RunnerState>>,
) -> Result<(), String> {
    let mut clients = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            result=clients.join_next(),if !clients.is_empty()=>{ if let Some(Err(error))=result {eprintln!("control handler: {error}");} },
            stream=listener.accept(),if clients.len()<16=>{
                let stream=stream.map_err(|e|e.to_string())?;
                let (dir,scheduler,state)=(dir.clone(),scheduler.clone(),state.clone());
                clients.spawn(async move {let _=tokio::time::timeout(Duration::from_secs(5),handle(stream,dir,scheduler,state)).await;});
            },
        }
    }
}
