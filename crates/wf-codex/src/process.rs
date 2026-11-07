use crate::CommandSpec;
use process_wrap::tokio::{ChildWrapper, CommandWrap, KillOnDrop};
use std::{io, process::Stdio};

#[derive(Debug)]
pub(crate) struct ProcessTree {
    pub child: Box<dyn ChildWrapper>,
    pub active: bool,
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
