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
        let socket_dir = socket_dir()?;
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

fn socket_dir_in(base: &std::path::Path) -> Result<tempfile::TempDir, String> {
    let directory = tempfile::Builder::new()
        .prefix("codex-wf-")
        .tempdir_in(base)
        .map_err(|error| error.to_string())?;
    if directory
        .path()
        .join("s")
        .as_os_str()
        .as_encoded_bytes()
        .len()
        >= 100
    {
        return Err("app-server socket path must be shorter than 100 bytes".into());
    }
    crate::private_socket_dir(directory.path())?;
    Ok(directory)
}

fn socket_dir() -> Result<tempfile::TempDir, String> {
    let primary = socket_dir_in(&std::env::temp_dir());
    #[cfg(unix)]
    {
        primary.or_else(|reason| {
            socket_dir_in(std::path::Path::new("/tmp"))
                .map_err(|fallback| format!("{reason}; fallback socket directory: {fallback}"))
        })
    }
    #[cfg(not(unix))]
    primary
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_server_socket_enforces_sun_path_and_private_permissions() {
        let base = tempfile::tempdir().unwrap();
        let too_long = base.path().join("x".repeat(120));
        std::fs::create_dir(&too_long).unwrap();
        assert!(socket_dir_in(&too_long).is_err());
        let socket = socket_dir_in(&std::env::temp_dir()).unwrap();
        assert!(socket.path().join("s").as_os_str().as_encoded_bytes().len() < 100);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                socket.path().metadata().unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        #[cfg(windows)]
        {
            use windows_acl::acl::{ACL, AceType};
            let acl = ACL::from_file_path(socket.path().to_str().unwrap(), false).unwrap();
            let owner = crate::private_socket::process_user_sid().unwrap();
            let entries = acl.all().unwrap();
            assert!(!entries.is_empty());
            assert!(
                entries
                    .iter()
                    .all(|entry| entry.string_sid == owner
                        && entry.entry_type == AceType::AccessAllow)
            );
        }
    }
}
