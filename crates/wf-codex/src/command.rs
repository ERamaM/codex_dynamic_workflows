use crate::CodexBackend;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};
use wf_core::{AgentSpec, SandboxMode};

#[derive(Debug, Clone)]
pub struct CommandSpec {
    pub program: PathBuf,
    pub cwd: PathBuf,
    pub args: Vec<OsString>,
    pub stdin: String,
}

#[must_use]
pub fn build_command(
    cfg: &CodexBackend,
    spec: &AgentSpec,
    schema_file: Option<&Path>,
) -> CommandSpec {
    let sandbox = match spec.sandbox {
        SandboxMode::ReadOnly => "read-only",
        SandboxMode::WorkspaceWrite => "workspace-write",
    };
    let mut args: Vec<OsString> = [
        "exec",
        "--json",
        "--ephemeral",
        "--skip-git-repo-check",
        "--sandbox",
        sandbox,
        "-c",
        // A disabled entry still needs a valid transport when the user has not installed it.
        "mcp_servers.codex-wf={command=\"codex-wf\",args=[\"mcp\"],enabled=false}",
    ]
    .into_iter()
    .map(Into::into)
    .collect();
    if let Some(model) = &spec.model {
        args.push(format!("--model={model}").into());
    }
    if let Some(effort) = &spec.effort {
        args.extend([
            "-c".into(),
            format!(
                "model_reasoning_effort={}",
                toml_edit::Value::from(effort.as_str())
            )
            .into(),
        ]);
    }
    if let Some(schema) = schema_file {
        args.extend(["--output-schema".into(), schema.as_os_str().to_owned()]);
    }
    args.push("-".into());
    CommandSpec {
        program: cfg.program.clone(),
        cwd: cfg.cwd.clone(),
        args,
        stdin: spec
            .resolved_type
            .as_ref()
            .filter(|role| !role.instructions.is_empty())
            .map_or_else(
                || spec.prompt.clone(),
                |role| format!("{}\n\n---\n\n{}", role.instructions, spec.prompt),
            ),
    }
}

#[derive(Debug, Clone)]
pub struct Env {
    pub path: Vec<PathBuf>,
    pub wsl: bool,
    pub override_program: Option<PathBuf>,
}
impl Env {
    #[must_use]
    pub fn current() -> Self {
        Self {
            path: std::env::var_os("PATH")
                .map(|p| std::env::split_paths(&p).collect())
                .unwrap_or_default(),
            wsl: cfg!(unix) && std::env::var_os("WSL_DISTRO_NAME").is_some(),
            override_program: std::env::var_os("CODEX_WF_CODEX")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from),
        }
    }
}

fn native(path: PathBuf, wsl: bool) -> Result<PathBuf, String> {
    if wsl
        && (path.starts_with("/mnt")
            || path
                .canonicalize()
                .is_ok_and(|path| path.starts_with("/mnt")))
    {
        return Err("WSL requires a native Linux Codex installation outside /mnt/".into());
    }
    if !path.is_file() {
        return Err(format!("Codex executable not found: {}", path.display()));
    }
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
    {
        // Resolve npm's package layout instead of executing untrusted prompt text via cmd.exe.
        let parent = path.parent().ok_or("Codex shim has no parent")?;
        let platform = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x64"
        };
        let triple = if cfg!(target_arch = "aarch64") {
            "aarch64-pc-windows-msvc"
        } else {
            "x86_64-pc-windows-msvc"
        };
        for base in [
            parent
                .join("node_modules/@openai/codex/node_modules/@openai")
                .join(format!("codex-win32-{platform}")),
            parent
                .join("node_modules/@openai")
                .join(format!("codex-win32-{platform}")),
            parent.join("node_modules/@openai/codex"),
        ] {
            let executable = base.join("vendor").join(triple).join("bin/codex.exe");
            if executable.is_file() {
                return Ok(executable);
            }
        }
        return Err(format!(
            "cannot resolve native executable behind {}",
            path.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if path
            .metadata()
            .map_err(|e| e.to_string())?
            .permissions()
            .mode()
            & 0o111
            == 0
        {
            return Err(format!("Codex file is not executable: {}", path.display()));
        }
    }
    Ok(path)
}

/// # Errors
/// Reports missing executables, unsupported npm layouts, or cross-environment paths.
pub fn resolve_codex(env: &Env) -> Result<PathBuf, String> {
    if let Some(program) = env
        .override_program
        .as_ref()
        .filter(|path| !path.as_os_str().is_empty())
    {
        return native(program.clone(), env.wsl);
    }
    let mut first_error = None;
    for directory in &env.path {
        for name in if cfg!(windows) {
            &["codex.exe", "codex.cmd", "codex.bat"][..]
        } else {
            &["codex"][..]
        } {
            let candidate = directory.join(name);
            if candidate.is_file() {
                match native(candidate, env.wsl) {
                    Ok(program) => return Ok(program),
                    Err(error) => {
                        first_error.get_or_insert(error);
                    }
                }
            }
        }
    }
    Err(first_error
        .unwrap_or_else(|| "Codex was not found on PATH; install a native Codex CLI".into()))
}
