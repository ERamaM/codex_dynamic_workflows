use crate::CommandSpec;
use process_wrap::tokio::{ChildWrapper, CommandWrap, KillOnDrop};
use std::{
    io::{self, Write},
    process::Stdio,
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncReadExt};

#[derive(Debug)]
pub(crate) struct ProcessTree {
    pub child: Box<dyn ChildWrapper>,
    pub active: bool,
}
impl ProcessTree {
    pub(crate) async fn terminate_and_reap(&mut self, grace: Duration) -> io::Result<()> {
        if self.child.try_wait()?.is_some() {
            self.active = false;
            return Ok(());
        }
        #[cfg(unix)]
        if !grace.is_zero() {
            allow_missing(self.child.signal(libc::SIGTERM))?;
            if let Ok(result) = tokio::time::timeout(grace, self.child.wait()).await {
                result?;
                self.active = false;
                return Ok(());
            }
        }
        let _ = grace;
        let kill = allow_missing(self.child.start_kill());
        let waited = self.child.wait().await;
        if waited.is_ok() {
            self.active = false;
        }
        kill.and(waited.map(|_| ()))
    }
}

fn allow_missing(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        #[cfg(unix)]
        Err(error) if error.raw_os_error() == Some(libc::ESRCH) => Ok(()),
        result => result,
    }
}
impl Drop for ProcessTree {
    fn drop(&mut self) {
        if self.active {
            let _ = self.child.start_kill();
        }
    }
}

pub(crate) fn spawn(spec: &CommandSpec) -> io::Result<ProcessTree> {
    let mut command = tokio::process::Command::new(&spec.program);
    if std::env::var_os("CODEX_HOME").is_some_and(|home| home.is_empty()) {
        command.env_remove("CODEX_HOME");
    }
    command
        .args(&spec.args)
        .current_dir(&spec.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    spawn_command(command)
}
pub(crate) fn spawn_command(command: tokio::process::Command) -> io::Result<ProcessTree> {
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
    Ok(ProcessTree {
        child: command.spawn()?,
        active: true,
    })
}

pub(crate) async fn stderr_tail(
    mut pipe: impl AsyncRead + Unpin,
    mut raw: Option<std::fs::File>,
) -> io::Result<Vec<u8>> {
    const TAIL: usize = 64 * 1024;
    let mut tail = Vec::new();
    let mut buf = [0; 8192];
    loop {
        let n = pipe.read(&mut buf).await?;
        if n == 0 {
            return Ok(tail);
        }
        if let Some(file) = raw.as_mut() {
            file.write_all(&buf[..n])?;
        }
        tail.extend_from_slice(&buf[..n]);
        if tail.len() > TAIL {
            tail.drain(..tail.len() - TAIL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancel_after_leader_exit_does_not_fail_with_esrch() -> io::Result<()> {
        let mut command = tokio::process::Command::new(std::env::current_exe()?);
        command
            .arg("--list")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut tree = spawn_command(command)?;
        assert!(tree.child.wait().await?.success());
        tree.terminate_and_reap(Duration::from_millis(100)).await?;
        assert!(!tree.active);
        Ok(())
    }
}
