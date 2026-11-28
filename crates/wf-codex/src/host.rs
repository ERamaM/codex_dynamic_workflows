mod server;
use crate::{CodexBackend, process::ProcessTree};
pub(crate) use server::run as run_server;
use std::{fs::OpenOptions, process::Stdio, time::Duration};
use wf_core::HostRequest;
fn base(cfg: &CodexBackend, request: &HostRequest) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(&cfg.program);
    command
        .current_dir(&request.cwd)
        .env("CODEX_HOME", &request.home)
        .env("CODEX_WF_HOME", &request.root)
        .env("CODEX_WF_SESSION_HOST", &request.host_id);
    command
}
fn frontend(cfg: &CodexBackend, request: &HostRequest) -> Result<ProcessTree, String> {
    let mut command = base(cfg, request);
    command.args([
        "--remote",
        &format!("unix://{}", request.socket.display()),
        "--no-alt-screen",
        "--sandbox",
        &request.sandbox,
    ]);
    if let Some(model) = &request.model {
        command.arg(format!("--model={model}"));
    }
    if let Some(prompt) = &request.prompt {
        command.arg("--").arg(prompt);
    }
    command
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let mut wrapped = process_wrap::tokio::CommandWrap::from(command);
    wrapped.wrap(process_wrap::tokio::KillOnDrop);
    #[cfg(windows)]
    wrapped.wrap(process_wrap::tokio::JobObject);
    // Keep the interactive frontend in the caller's foreground process group.
    // A separate Unix process group would receive SIGTTIN when reading its TTY.
    Ok(ProcessTree {
        child: wrapped.spawn().map_err(|e| e.to_string())?,
        active: true,
    })
}

fn private_log(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

pub(crate) async fn socket_ready(path: &std::path::Path) -> Result<bool, String> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        #[cfg(unix)]
        use std::os::unix::net::UnixStream;
        #[cfg(windows)]
        use uds_windows::UnixStream;
        if !path.try_exists().map_err(|error| error.to_string())? {
            return Ok(false);
        }
        match UnixStream::connect(path) {
            Ok(_) => Ok(true),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound
                        | std::io::ErrorKind::ConnectionRefused
                        | std::io::ErrorKind::ConnectionReset
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(error.to_string()),
        }
    })
    .await
    .map_err(|error| error.to_string())?
}
async fn ready(server: &mut ProcessTree, request: &HostRequest) -> Result<(), String> {
    let start = tokio::time::Instant::now();
    loop {
        if let Some(code) = server.child.try_wait().map_err(|e| e.to_string())? {
            return Err(format!(
                "dedicated app-server exited {code}; see {}",
                request.log.display()
            ));
        }
        if socket_ready(&request.socket).await? {
            return Ok(());
        }
        if start.elapsed() >= Duration::from_secs(30) {
            return Err(format!(
                "dedicated app-server did not create private socket; see {}",
                request.log.display()
            ));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
fn supervisor(cfg: &CodexBackend, request: &HostRequest) -> Result<ProcessTree, String> {
    let log =
        private_log(&request.log.with_file_name("supervisor.log")).map_err(|e| e.to_string())?;
    let mut command = tokio::process::Command::new(&request.supervisor);
    command
        .args(["session-server", &request.host_id])
        .current_dir(&request.cwd)
        .env("CODEX_HOME", &request.home)
        .env("CODEX_WF_HOME", &request.root)
        .env("CODEX_WF_CODEX", &cfg.program)
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    let mut command = process_wrap::tokio::CommandWrap::from(command);
    // The Unix supervisor intentionally outlives a killed launcher: its kernel
    // lease check stops the app-server. It has no controlling terminal.
    #[cfg(unix)]
    command.wrap(process_wrap::tokio::ProcessSession);
    #[cfg(windows)]
    {
        command.wrap(process_wrap::tokio::CreationFlags(
            windows::Win32::System::Threading::CREATE_NO_WINDOW,
        ));
        command.wrap(process_wrap::tokio::JobObject);
    }
    Ok(ProcessTree {
        child: command.spawn().map_err(|e| e.to_string())?,
        active: false,
    })
}
async fn client(
    cfg: &CodexBackend,
    request: &HostRequest,
    server: &mut ProcessTree,
) -> Result<Option<i32>, String> {
    ready(server, request).await?;
    let mut client = frontend(cfg, request)?;
    let result = tokio::select! {code=client.child.wait()=>{client.active=false;code.map(|status|status.code()).map_err(|e|e.to_string())},code=server.child.wait()=>Err(format!("dedicated supervisor stopped: {code:?}"))};
    if client.active {
        client
            .terminate_and_reap(Duration::from_millis(150))
            .await
            .map_err(|e| e.to_string())?;
    }
    result
}
pub(crate) async fn run(cfg: &CodexBackend, request: HostRequest) -> Result<Option<i32>, String> {
    if !matches!(request.sandbox.as_str(), "read-only" | "workspace-write")
        || !request.supervisor.is_absolute()
        || !request.root.is_absolute()
        || request.host_id.is_empty()
        || !request
            .host_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("invalid hosted frontend specification".into());
    }
    let mut server = supervisor(cfg, &request)?;
    let result = client(cfg, &request, &mut server).await;
    let stop = request
        .root
        .join("sessions")
        .join(&request.host_id)
        .join("stop");
    match OpenOptions::new().write(true).create_new(true).open(stop) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => {
            let mut reason = format!("cannot request supervisor shutdown: {e}");
            if let Err(cleanup) = server.terminate_and_reap(Duration::from_millis(150)).await {
                use std::fmt::Write as _;
                let _ = write!(reason, "; supervisor cleanup: {cleanup}");
            }
            return Err(reason);
        }
    }
    let Ok(status) = tokio::time::timeout(Duration::from_secs(5), server.child.wait()).await else {
        server
            .terminate_and_reap(Duration::from_millis(150))
            .await
            .map_err(|error| {
                format!("supervisor shutdown exceeded 5 seconds and cleanup failed: {error}")
            })?;
        return Err("supervisor shutdown exceeded 5 seconds; inspect supervisor.log".into());
    };
    let status = status.map_err(|e| e.to_string())?;
    if !status.success() && result.is_ok() {
        return Err(format!(
            "supervisor exited {status}; inspect supervisor.log"
        ));
    }
    result
}
