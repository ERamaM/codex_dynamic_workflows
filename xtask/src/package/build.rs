mod paths;
use std::{
    path::{Path, PathBuf},
    process::Command,
};
pub(super) fn target_dir(root: &Path) -> Result<PathBuf, String> {
    let output = Command::new("cargo")
        .current_dir(root)
        .args(["metadata", "--no-deps", "--format-version", "1", "--locked"])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into());
    }
    let value: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    value["target_directory"]
        .as_str()
        .map(PathBuf::from)
        .ok_or_else(|| "cargo metadata did not provide target_directory".into())
}
pub(super) fn binary(root: &Path, target: &str) -> Result<PathBuf, String> {
    println!("Building native static release: {target}");
    let build_dir = target_dir(root)?;
    let remaps = paths::build_remaps(root, &build_dir);
    let mut command = Command::new("cargo");
    command.current_dir(root).args([
        "build",
        "--release",
        "--locked",
        "-p",
        "codex-wf",
        "--bin",
        "codex-wf",
        "--target",
        target,
    ]);
    if target.ends_with("musl") {
        command
            .env_remove("RUSTFLAGS")
            .env(
                "CARGO_ENCODED_RUSTFLAGS",
                paths::encoded_rustflags(&remaps, false),
            )
            .env_remove("CFLAGS")
            .env("CC_SHELL_ESCAPED_FLAGS", "1")
            .env("CC_x86_64_unknown_linux_musl", "musl-gcc")
            .env(
                "CFLAGS_x86_64_unknown_linux_musl",
                paths::musl_cflags(&remaps),
            );
    } else {
        command
            .env_remove("RUSTFLAGS")
            .env("CC_SHELL_ESCAPED_FLAGS", "1")
            .env("CFLAGS_x86_64_pc_windows_msvc", paths::msvc_cflags(&remaps))
            .env(
                "CARGO_ENCODED_RUSTFLAGS",
                paths::encoded_rustflags(&remaps, true),
            );
    }
    let status = command.status().map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!(
            "static release build failed for {target}: {status}"
        ));
    }
    let name = if target.ends_with("msvc") {
        "codex-wf.exe"
    } else {
        "codex-wf"
    };
    let binary = build_dir.join(target).join("release").join(name);
    paths::verify_binary(&binary, &remaps)?;
    Ok(binary)
}
