use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
fn windows_path(path: &Path) -> Result<String, String> {
    let text = path.to_str().ok_or("WSL transfer paths must be Unicode")?;
    if let Some(tail) = text.strip_prefix(r"\\?\UNC\") {
        Ok(format!(r"\\{tail}"))
    } else {
        Ok(text.strip_prefix(r"\\?\").unwrap_or(text).into())
    }
}
pub(super) fn run(
    root: &Path,
    commit: &str,
    inputs: Option<(&Path, &Path, &Path)>,
) -> Result<(), String> {
    let distro = std::env::var("CODEX_WF_WSL_DISTRO").unwrap_or_else(|_| "Ubuntu".into());
    let repo =
        std::env::var("CODEX_WF_LINUX_REPO").unwrap_or_else(|_| "code/dynamic_workflow".into());
    let setup = std::env::var("CODEX_WF_LINUX_ENV").unwrap_or_default();
    let (mode, binary, provenance, output) = if let Some((binary, provenance, output)) = inputs {
        (
            "build",
            windows_path(binary)?,
            windows_path(provenance)?,
            windows_path(output)?,
        )
    } else {
        ("sync", String::new(), String::new(), String::new())
    };
    let mut child = Command::new("wsl.exe")
        .args([
            "-d",
            &distro,
            "-e",
            "bash",
            "-s",
            "--",
            mode,
            &windows_path(root)?,
            &repo,
            commit,
            &setup,
            &binary,
            &provenance,
            &output,
        ])
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    child
        .stdin
        .take()
        .ok_or("WSL script input unavailable")?
        .write_all(include_bytes!("wsl.sh"))
        .map_err(|e| e.to_string())?;
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("WSL {mode} failed: {status}"))
    }
}
