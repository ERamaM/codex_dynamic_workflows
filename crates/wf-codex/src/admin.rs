//! Non-agent Codex commands still use `AgentBackend` and disposable configuration.
use crate::{CodexBackend, process};
use std::{process::Stdio, time::Duration};
use tokio::io::AsyncReadExt;
use wf_core::BackendRequest;

pub(crate) async fn execute(
    backend: &CodexBackend,
    request: BackendRequest,
) -> Result<String, String> {
    let home = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut command = tokio::process::Command::new(&backend.program);
    command
        .env("CODEX_HOME", home.path())
        .current_dir(home.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match &request {
        BackendRequest::Version => {
            command.arg("--version");
        }
        BackendRequest::RegisterMcp { executable } => {
            command
                .args(["mcp", "add", "codex-wf", "--"])
                .arg(executable)
                .arg("mcp");
        }
    }
    let mut child = process::spawn_command(command).map_err(|e| e.to_string())?;
    let stdout = child
        .child
        .stdout()
        .take()
        .ok_or("Codex administrative stdout unavailable")?;
    let stderr = child
        .child
        .stderr()
        .take()
        .ok_or("Codex administrative stderr unavailable")?;
    let result = tokio::time::timeout(Duration::from_secs(30), async {
        let mut bytes = Vec::new();
        let mut stdout = stdout.take(1024 * 1024 + 1);
        let (_, errors, status) = tokio::try_join!(
            stdout.read_to_end(&mut bytes),
            process::stderr_tail(stderr, None),
            child.child.wait()
        )?;
        Ok::<_, std::io::Error>((bytes, errors, status))
    })
    .await;
    let (stdout, stderr, status) = match result {
        Ok(Ok(output)) => {
            child.active = false;
            output
        }
        failed => {
            child
                .terminate_and_reap(Duration::from_millis(150))
                .await
                .map_err(|e| e.to_string())?;
            return Err(match failed {
                Ok(Err(error)) => error.to_string(),
                _ => "Codex administrative command timed out after 30 seconds".into(),
            });
        }
    };
    if !status.success() {
        return Err(format!(
            "Codex administrative command exited {}: {}",
            status,
            String::from_utf8_lossy(&stderr)
        ));
    }
    if stdout.len() > 1024 * 1024 {
        return Err("Codex administrative stdout exceeded 1 MiB".into());
    }
    match request {
        BackendRequest::Version => String::from_utf8(stdout).map_err(|e| e.to_string()),
        BackendRequest::RegisterMcp { .. } => {
            std::fs::read_to_string(home.path().join("config.toml")).map_err(|e| e.to_string())
        }
    }
}
