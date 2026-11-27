use super::WatchPaths;
use std::{
    fs::OpenOptions,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
/// # Errors
/// Reports spawn/early worker failure with its durable diagnostic log path.
pub fn launch(paths: &WatchPaths) -> Result<u32, String> {
    launch_with_program(paths, &std::env::current_exe().map_err(|e| e.to_string())?)
}
/// # Errors
/// Launches the same hidden worker using an explicitly selected native binary.
pub fn launch_with_program(paths: &WatchPaths, program: &Path) -> Result<u32, String> {
    let log_path = paths.path().join("watcher.log");
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|e| e.to_string())?;
    let mut command = Command::new(program);
    command
        .args(["watcher", paths.id()])
        .env("CODEX_WF_HOME", paths.root())
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    let mut command = process_wrap::std::CommandWrap::from(command);
    #[cfg(windows)]
    command.wrap(process_wrap::std::CreationFlags(
        windows::Win32::System::Threading::DETACHED_PROCESS
            | windows::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP,
    ));
    #[cfg(unix)]
    command.wrap(process_wrap::std::ProcessSession);
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let pid = child.id();
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            if !status.success() {
                return Err(format!(
                    "watcher exited {status}; inspect {}",
                    log_path.display()
                ));
            }
            break;
        }
        if paths.saved_state()?.status != "approved" || start.elapsed() >= Duration::from_secs(1) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    #[cfg(unix)]
    crate::commands::run::reap_background(child)?;
    Ok(pid)
}
