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
        command.arg("--model").arg(model);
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
async fn ready(server: &mut ProcessTree, request: &HostRequest) -> Result<(), String> {
    let start = tokio::time::Instant::now();
    loop {
        if let Some(code) = server.child.try_wait().map_err(|e| e.to_string())? {
            return Err(format!(
                "dedicated app-server exited {code}; see {}",
                request.log.display()
            ));
        }
        if request.socket.try_exists().map_err(|e| e.to_string())? {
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
    let log = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(request.log.with_file_name("supervisor.log"))
        .map_err(|e| e.to_string())?;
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
        client.child.start_kill().map_err(|e| e.to_string())?;
        client.child.wait().await.map_err(|e| e.to_string())?;
        client.active = false;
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
        Err(e) => return Err(format!("cannot request supervisor shutdown: {e}")),
    }
    let status = tokio::time::timeout(Duration::from_secs(5), server.child.wait())
        .await
        .map_err(|_| "supervisor shutdown exceeded 5 seconds; inspect supervisor.log")?
        .map_err(|e| e.to_string())?;
    if !status.success() && result.is_ok() {
        return Err(format!(
            "supervisor exited {status}; inspect supervisor.log"
        ));
    }
    result
}
