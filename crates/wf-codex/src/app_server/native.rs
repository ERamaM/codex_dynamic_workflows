use crate::{CodexBackend, host, process, session_rpc};
use std::{process::Stdio, time::Duration};
use tokio::sync::Mutex;
use wf_core::{BackendRequest, HostAdminBackend};

#[derive(Debug)]
pub(super) struct Processes {
    proxy: Mutex<process::ProcessTree>,
    server: Mutex<process::ProcessTree>,
    _socket_dir: tempfile::TempDir,
}

pub(super) const DISABLE_WORKFLOW_MCP: &str =
    "mcp_servers.codex-wf={command=\"codex-wf\",args=[\"mcp\"],enabled=false}";

/// Checks the administrative version output without starting a server.
///
/// # Errors
/// Reports an unsupported or unrecognized version.
pub fn app_server_compatible(version: &str) -> Result<(), String> {
    let version = version
        .trim()
        .strip_prefix("codex-cli ")
        .ok_or("unrecognized Codex --version output")?
        .parse::<semver::Version>()
        .map_err(|error| error.to_string())?;
    if version < semver::Version::new(0, 167, 0) || !version.pre.is_empty() {
        return Err(format!(
            "app-server requires stable Codex 0.167.0 or newer (found {version})"
        ));
    }
    Ok(())
}

impl Processes {
    pub(super) async fn launch(
        exec: &CodexBackend,
    ) -> Result<(Self, session_rpc::ProxyIo), String> {
        app_server_compatible(&exec.manage(BackendRequest::Version).await?)?;
        // The system temp directory keeps the AF_UNIX path independent of long run IDs.
        let socket_dir = tempfile::Builder::new()
            .prefix("codex-wf-")
            .tempdir()
            .map_err(|error| error.to_string())?;
        let socket = socket_dir.path().join("s");
        let log = tempfile::Builder::new()
            .prefix("app-server-")
            .suffix(".log")
            .tempfile_in(&exec.run_dir)
            .map_err(|error| error.to_string())?
            .keep()
            .map_err(|error| error.to_string())?
            .0;
        let mut command = tokio::process::Command::new(&exec.program);
        command
            .args(["-c", DISABLE_WORKFLOW_MCP, "app-server", "--listen"])
            .arg(format!("unix://{}", socket.display()))
            .current_dir(&exec.cwd)
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(|error| error.to_string())?)
            .stderr(log);
        if std::env::var_os("CODEX_HOME").is_some_and(|home| home.is_empty()) {
            command.env_remove("CODEX_HOME");
        }
        let mut server = process::spawn_command(command).map_err(|error| error.to_string())?;
        if let Err(reason) = await_socket(&mut server, &socket).await {
            let _ = server.terminate_and_reap(Duration::from_millis(150)).await;
            return Err(reason);
        }
        let (mut proxy, io) = match session_rpc::spawn_proxy(exec, &socket, None) {
            Ok(transport) => transport,
            Err(error) => {
                let _ = server.terminate_and_reap(Duration::from_millis(150)).await;
                return Err(error);
            }
        };
        if let Some(stderr) = proxy.child.stderr().take() {
            tokio::spawn(process::stderr_tail(stderr, None));
        }
        Ok((
            Self {
                proxy: Mutex::new(proxy),
                server: Mutex::new(server),
                _socket_dir: socket_dir,
            },
            io,
        ))
    }

    pub(super) async fn shutdown(&self) -> Result<(), String> {
        let grace = Duration::from_millis(150);
        let proxy = self.proxy.lock().await.terminate_and_reap(grace).await;
        let server = self.server.lock().await.terminate_and_reap(grace).await;
        proxy.and(server).map_err(|error| error.to_string())
    }
}

async fn await_socket(
    server: &mut process::ProcessTree,
    socket: &std::path::Path,
) -> Result<(), String> {
    let result = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(status) = server.child.try_wait().map_err(|error| error.to_string())? {
                return Err(format!("private app-server exited {status}"));
            }
            if host::socket_ready(socket).await? {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    result.map_err(|_| "private app-server socket did not become ready".to_string())?
}
