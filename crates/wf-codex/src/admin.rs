//! Non-agent Codex commands still use `AgentBackend` and disposable configuration.
use crate::CodexBackend;
use std::{process::Stdio, time::Duration};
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
        .kill_on_drop(true);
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
    let output = tokio::time::timeout(Duration::from_secs(30), command.output())
        .await
        .map_err(|_| "Codex administrative command timed out after 30 seconds")?
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "Codex administrative command exited {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    match request {
        BackendRequest::Version => String::from_utf8(output.stdout).map_err(|e| e.to_string()),
        BackendRequest::RegisterMcp { .. } => {
            std::fs::read_to_string(home.path().join("config.toml")).map_err(|e| e.to_string())
        }
    }
}
