use crate::{CodexBackend, CommandSpec, process};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    sync::mpsc,
};
use tokio_util::sync::CancellationToken;
use wf_core::{CommandEvent, CommandRequest};

fn build(backend: &CodexBackend, request: &CommandRequest) -> CommandSpec {
    let mut args = vec![
        "sandbox".into(),
        "-P".into(),
        ":read-only".into(),
        "-C".into(),
        request.cwd.as_os_str().to_owned(),
        "--".into(),
        request.program.as_os_str().to_owned(),
    ];
    args.extend(request.args.iter().cloned());
    CommandSpec {
        program: backend.program.clone(),
        cwd: request.cwd.clone(),
        args,
        stdin: String::new(),
    }
}
async fn pipe(
    mut reader: impl AsyncRead + Unpin,
    events: mpsc::Sender<CommandEvent>,
    stderr: bool,
) -> Result<(), String> {
    let mut bytes = [0; 4096];
    loop {
        let count = reader.read(&mut bytes).await.map_err(|e| e.to_string())?;
        if count == 0 {
            return Ok(());
        }
        let bytes = bytes[..count].to_vec();
        events
            .send(if stderr {
                CommandEvent::Stderr(bytes)
            } else {
                CommandEvent::Stdout(bytes)
            })
            .await
            .map_err(|_| "monitor output receiver closed")?;
    }
}
pub(crate) async fn run(
    backend: &CodexBackend,
    request: CommandRequest,
    events: mpsc::Sender<CommandEvent>,
    cancel: CancellationToken,
) -> Result<Option<i32>, String> {
    if !request.home.is_absolute() || !request.home.is_dir() {
        return Err("sandboxed monitor requires its explicit existing Codex home".into());
    }
    let spec = build(backend, &request);
    let mut command = tokio::process::Command::new(spec.program);
    command
        .args(spec.args)
        .current_dir(spec.cwd)
        .env("CODEX_HOME", request.home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut tree = process::spawn_command(command).map_err(|e| e.to_string())?;
    let stdout = tree
        .child
        .stdout()
        .take()
        .ok_or("sandbox monitor stdout unavailable")?;
    let stderr = tree
        .child
        .stderr()
        .take()
        .ok_or("sandbox monitor stderr unavailable")?;
    let result = tokio::select! {
        biased;
        ()=cancel.cancelled()=>None,
        result=async {tokio::try_join!(pipe(stdout,events.clone(),false),pipe(stderr,events,true),async {tree.child.wait().await.map_err(|e|e.to_string())})}=>Some(result),
    };
    match result {
        None => {
            tree.terminate_and_reap(Duration::from_millis(150))
                .await
                .map_err(|e| e.to_string())?;
            Ok(None)
        }
        Some(Ok(((), (), status))) => {
            tree.active = false;
            Ok(status.code())
        }
        Some(Err(error)) => {
            tree.terminate_and_reap(Duration::ZERO)
                .await
                .map_err(|cleanup| format!("{error}; monitor cleanup failed: {cleanup}"))?;
            Err(error)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sandbox_command_pins_read_only_and_preserves_shell_arguments() {
        let backend = CodexBackend {
            program: "native-codex".into(),
            cwd: "unused".into(),
            run_dir: "unused".into(),
        };
        let request = CommandRequest {
            program: "powershell.exe".into(),
            args: vec!["-Command".into(), "literal 'quotes' café\nnext".into()],
            cwd: "path with spaces".into(),
            home: "private-home".into(),
        };
        let command = build(&backend, &request);
        assert_eq!(command.args[0], "sandbox");
        assert_eq!(command.args[2], ":read-only");
        assert_eq!(command.args.last(), request.args.last());
        assert!(
            command
                .args
                .iter()
                .all(|arg| !arg.to_string_lossy().contains("bypass")
                    && !arg.to_string_lossy().contains("danger-full"))
        );
    }
}
