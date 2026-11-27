use process_wrap::tokio::{CommandWrap, KillOnDrop};
use std::{pin::Pin, process::Stdio};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    sync::mpsc,
};
use tokio_util::sync::CancellationToken;
use wf_core::{CommandEvent, CommandRequest};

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
        let chunk = bytes[..count].to_vec();
        events
            .send(if stderr {
                CommandEvent::Stderr(chunk)
            } else {
                CommandEvent::Stdout(chunk)
            })
            .await
            .map_err(|_| "monitor output receiver closed")?;
    }
}
pub(super) async fn run(
    request: CommandRequest,
    events: mpsc::Sender<CommandEvent>,
    cancel: CancellationToken,
) -> Result<Option<i32>, String> {
    let mut command = tokio::process::Command::new(request.program);
    command
        .args(request.args)
        .current_dir(request.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut command = CommandWrap::from(command);
    command.wrap(KillOnDrop);
    #[cfg(windows)]
    {
        command.wrap(process_wrap::tokio::CreationFlags(
            windows::Win32::System::Threading::CREATE_NO_WINDOW,
        ));
        command.wrap(process_wrap::tokio::JobObject);
    }
    #[cfg(unix)]
    command.wrap(process_wrap::tokio::ProcessGroup::leader());
    let mut child = command
        .spawn()
        .map_err(|e| format!("cannot launch monitor shell: {e}"))?;
    let stdout = child.stdout().take().ok_or("monitor stdout unavailable")?;
    let stderr = child.stderr().take().ok_or("monitor stderr unavailable")?;
    let result = tokio::select! {
        biased;
        ()=cancel.cancelled()=>None,
        result=async {tokio::try_join!(pipe(stdout,events.clone(),false),pipe(stderr,events,true),async {child.wait().await.map_err(|e|e.to_string())})}=>Some(result),
    };
    match result {
        None => {
            if child
                .try_wait()
                .map_err(|error| error.to_string())?
                .is_none()
                && let Err(error) = Pin::from(child.kill()).await
                && !child.try_wait().is_ok_and(|status| status.is_some())
            {
                return Err(error.to_string());
            }
            Ok(None)
        }
        Some(Ok(((), (), status))) => Ok(status.code()),
        Some(Err(error)) => {
            if child.try_wait().is_ok_and(|status| status.is_none()) {
                let _ = Pin::from(child.kill()).await;
            }
            Err(error)
        }
    }
}
