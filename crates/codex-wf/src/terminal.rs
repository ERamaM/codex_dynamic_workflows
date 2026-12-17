//! Native panel command planning; executable and arguments never pass through a shell.
use serde::Serialize;
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use wf_core::config::{PanelConfig, PanelPreference};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Linux,
}
#[derive(Debug, Clone)]
pub struct TerminalEnv {
    pub platform: Platform,
    pub tmux: Option<String>,
    pub tmux_pane: Option<String>,
    pub wt_session: Option<String>,
    pub distro: Option<String>,
    pub executable: PathBuf,
    pub state_root: PathBuf,
    pub wt: Option<PathBuf>,
    pub tmux_program: Option<PathBuf>,
    pub console_host: Option<PathBuf>,
    pub extended: ExtendedTerminals,
}
#[derive(Debug, Default, Clone)]
pub struct ExtendedTerminals {
    pub wezterm: Option<(PathBuf, String)>,
    pub kitty: Option<(PathBuf, String, String)>,
    pub zellij: Option<PathBuf>,
    pub integrated: Option<String>,
}

impl TerminalEnv {
    /// # Errors
    /// Reports an unavailable current executable.
    pub fn current(state_root: PathBuf) -> Result<Self, String> {
        let present = |key| std::env::var(key).ok().filter(|v| !v.is_empty());
        Ok(Self {
            platform: if cfg!(windows) {
                Platform::Windows
            } else {
                Platform::Linux
            },
            tmux: present("TMUX"),
            tmux_pane: present("TMUX_PANE"),
            wt_session: present("WT_SESSION"),
            distro: present("WSL_DISTRO_NAME"),
            executable: std::env::current_exe().map_err(|e| e.to_string())?,
            state_root,
            wt: find("wt.exe"),
            extended: ExtendedTerminals {
                wezterm: program("wezterm")
                    .zip(present("WEZTERM_PANE").filter(|id| numeric_id(id))),
                kitty: program("kitten")
                    .zip(present("KITTY_WINDOW_ID").filter(|id| numeric_id(id)))
                    .zip(present("KITTY_LISTEN_ON"))
                    .map(|((program, window), address)| (program, window, address)),
                zellij: present("ZELLIJ").and_then(|_| program("zellij")),
                integrated: match present("TERM_PROGRAM").as_deref() {
                    Some("ghostty") => Some("Ghostty".into()),
                    Some("vscode") => Some("VS Code / Cursor".into()),
                    _ if present("VSCODE_PID").is_some() => Some("VS Code / Cursor".into()),
                    _ => None,
                },
            },
            tmux_program: find("tmux"),
            console_host: std::env::var_os("SystemRoot")
                .map(PathBuf::from)
                .map(|p| p.join("System32").join("conhost.exe"))
                .filter(|p| p.is_file()),
        })
    }
}
fn numeric_id(value: &str) -> bool {
    value.bytes().all(|byte| byte.is_ascii_digit())
}

fn program(name: &str) -> Option<PathBuf> {
    if cfg!(windows) {
        find(&format!("{name}.exe"))
    } else {
        find(name)
    }
}

fn find(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|p| p.join(name))
        .find(|p| p.is_file())
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub focus: Option<Box<Self>>,
    pub detached: bool,
}
impl CommandSpec {
    /// # Errors
    /// Reports spawn failure, unsuccessful launcher exit or launcher timeout.
    pub fn launch(&self) -> Result<(), String> {
        execute(self)
    }
    fn new(program: PathBuf, cwd: &Path, args: &[&str]) -> Self {
        Self {
            program,
            args: args.iter().map(OsString::from).collect(),
            cwd: cwd.into(),
            focus: None,
            detached: false,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelPlan {
    Tmux(CommandSpec),
    WindowsTerminal(CommandSpec),
    NewWindow(CommandSpec),
    NativeSplit {
        terminal: &'static str,
        command: CommandSpec,
    },
    Manual {
        command: String,
        reason: String,
    },
}
fn panel_args(env: &TerminalEnv, id: &str) -> Vec<OsString> {
    vec![
        display_path(&env.executable, env.platform)
            .as_os_str()
            .into(),
        "watch".into(),
        id.into(),
        "--state-root".into(),
        display_path(&env.state_root, env.platform)
            .as_os_str()
            .into(),
    ]
}

fn display_path(path: &Path, platform: Platform) -> std::borrow::Cow<'_, Path> {
    if platform == Platform::Windows {
        wf_store::windows_display_path(path)
    } else {
        std::borrow::Cow::Borrowed(path)
    }
}
fn quote(value: &OsStr, platform: Platform) -> String {
    let value = value.to_string_lossy();
    format!(
        "'{}'",
        value.replace(
            '\'',
            if platform == Platform::Windows {
                "''"
            } else {
                "'\"'\"'"
            }
        )
    )
}
fn manual_for(env: &TerminalEnv, id: &str, subcommand: &str) -> String {
    let mut args = panel_args(env, id);
    args[1] = subcommand.into();
    let command = args
        .iter()
        .map(|v| quote(v, env.platform))
        .collect::<Vec<_>>()
        .join(" ");
    if env.platform == Platform::Windows {
        format!("& {command}")
    } else {
        command
    }
}

fn manual(env: &TerminalEnv, id: &str) -> String {
    manual_for(env, id, "watch")
}

/// Build a portable manual command with the real executable and state root.
#[must_use]
pub fn manual_panel_command(root: &Path, id: &str, subcommand: &str) -> String {
    match TerminalEnv::current(root.to_path_buf()) {
        Ok(env) => manual_for(&env, id, subcommand),
        Err(_) if subcommand == "ui" => format!("codex-wf ui {id} --port 0"),
        Err(_) => format!("codex-wf {subcommand} {id}"),
    }
}

fn native_split(
    env: &TerminalEnv,
    run_id: &str,
    cwd: &Path,
    panel: &PanelConfig,
) -> Option<PanelPlan> {
    let choose =
        |terminal| matches!(panel.preferred, PanelPreference::Auto) || panel.preferred == terminal;
    let size = format!("{:.0}", 100.0 * panel.split_size);
    let (terminal, mut command) = if choose(PanelPreference::Zellij)
        && let Some(program) = &env.extended.zellij
    {
        (
            "Zellij split",
            CommandSpec::new(
                program.clone(),
                cwd,
                &[
                    "action",
                    "new-pane",
                    "--direction",
                    "right",
                    "--no-focus",
                    "--close-on-exit",
                ],
            ),
        )
    } else if choose(PanelPreference::Wezterm)
        && let Some((program, pane)) = &env.extended.wezterm
    {
        let mut command = CommandSpec::new(
            program.clone(),
            cwd,
            &[
                "cli",
                "split-pane",
                "--pane-id",
                pane,
                "--right",
                "--percent",
                &size,
            ],
        );
        command.focus = Some(Box::new(CommandSpec::new(
            program.clone(),
            cwd,
            &["cli", "activate-pane", "--pane-id", pane],
        )));
        ("WezTerm split", command)
    } else if choose(PanelPreference::Kitty)
        && let Some((program, window, address)) = &env.extended.kitty
    {
        (
            "Kitty split",
            CommandSpec::new(
                program.clone(),
                cwd,
                &[
                    "@",
                    "--to",
                    address,
                    "launch",
                    "--location=vsplit",
                    "--keep-focus",
                    "--bias",
                    &size,
                    "--next-to",
                    &format!("id:{window}"),
                ],
            ),
        )
    } else {
        return None;
    };
    command
        .args
        .extend(["--cwd".into(), cwd.as_os_str().into(), "--".into()]);
    command.args.extend(panel_args(env, run_id));
    Some(PanelPlan::NativeSplit { terminal, command })
}
#[must_use]
pub fn plan_panel(env: &TerminalEnv, run_id: &str, cwd: &Path) -> PanelPlan {
    plan_configured_panel(env, run_id, cwd, &PanelConfig::default())
}

#[must_use]
pub fn plan_configured_panel(
    env: &TerminalEnv,
    run_id: &str,
    cwd: &Path,
    panel: &PanelConfig,
) -> PanelPlan {
    let fallback = |reason: &str| PanelPlan::Manual {
        command: manual(env, run_id),
        reason: reason.into(),
    };
    if wf_store::RunDir::open(&env.state_root, run_id).is_err() {
        return fallback("invalid run identifier");
    }
    let displayed = display_path(cwd, env.platform);
    let cwd = displayed.as_ref();
    let preferred = panel.preferred;
    if preferred == PanelPreference::Manual {
        return fallback("panel is configured for manual opening");
    }
    if preferred == PanelPreference::Web {
        return PanelPlan::Manual {
            command: manual_for(env, run_id, "ui"),
            reason: "open the local web dashboard with the supplied command".into(),
        };
    }
    if matches!(preferred, PanelPreference::Auto | PanelPreference::Tmux)
        && env.platform == Platform::Linux
        && env.tmux.is_some()
    {
        let (Some(program), Some(pane)) = (&env.tmux_program, &env.tmux_pane) else {
            return fallback("tmux executable or calling pane is unavailable");
        };
        let mut command = CommandSpec::new(
            program.clone(),
            cwd,
            &["split-window", "-h", "-d", "-t", pane, "--"],
        );
        command
            .args
            .insert(1, format!("{:.0}%", 100.0 * panel.split_size).into());
        command.args.insert(1, "-l".into());
        command.args.extend(panel_args(env, run_id));
        return PanelPlan::Tmux(command);
    }
    if let Some(plan) = native_split(env, run_id, cwd, panel) {
        return plan;
    }
    if matches!(preferred, PanelPreference::Auto | PanelPreference::Wt)
        && env.wt_session.is_some()
        && let Some(wt) = &env.wt
    {
        let size = panel.split_size.to_string();
        // WT_SESSION identifies a pane session, not an addressable window.
        // Window 0 is the most recently used Windows Terminal window.
        let mut command = CommandSpec::new(
            wt.clone(),
            cwd,
            &["-w", "0", "split-pane", "-V", "--size", &size],
        );
        if env.platform == Platform::Linux {
            let Some(distro) = &env.distro else {
                return fallback("WSL distribution is unavailable");
            };
            command.args.extend([
                "wsl.exe".into(),
                "-d".into(),
                distro.into(),
                "--cd".into(),
                cwd.as_os_str().into(),
                "--".into(),
            ]);
        } else {
            command.args.extend(["-d".into(), cwd.as_os_str().into()]);
        }
        command.args.extend(panel_args(env, run_id));
        let Some(escaped) = command
            .args
            .iter()
            .map(|arg| wt_argument(arg))
            .collect::<Option<Vec<_>>>()
        else {
            return fallback("Windows Terminal arguments must be Unicode");
        };
        command.args = escaped;
        command
            .args
            .extend([";", "move-focus", "previous"].map(OsString::from));
        return PanelPlan::WindowsTerminal(command);
    }
    if preferred == PanelPreference::Auto
        && env.platform == Platform::Windows
        && env.extended.integrated.is_none()
        && let Some(program) = &env.console_host
    {
        // Inbox conhost can launch a client directly, including without Windows Terminal:
        // https://github.com/microsoft/terminal/blob/main/doc/specs/%23492%20-%20Default%20Terminal/spec.md
        let mut command = CommandSpec::new(program.clone(), cwd, &["--"]);
        command.args.extend(panel_args(env, run_id));
        command.detached = true;
        return PanelPlan::NewWindow(command);
    }
    fallback(&unavailable_terminal_reason(env, preferred))
}

fn wt_argument(value: &OsStr) -> Option<OsString> {
    // WT removes one backslash immediately before each literal semicolon.
    // Insert a fresh one even when the input already has a path separator.
    value.to_str().map(|value| value.replace(';', "\\;").into())
}

fn unavailable_terminal_reason(env: &TerminalEnv, preferred: PanelPreference) -> String {
    let terminal = match (preferred, &env.extended.integrated) {
        (PanelPreference::Auto, Some(name)) => format!("{name} has no supported external split"),
        (PanelPreference::Auto, None) => "no supported terminal detected".into(),
        _ => "configured terminal is unavailable".into(),
    };
    format!("{terminal}; open the panel with the supplied command")
}
#[derive(Debug, Serialize)]
pub struct PanelOutcome {
    pub opened: bool,
    pub command: String,
    pub warning: Option<String>,
}
pub fn open_with(
    env: &TerminalEnv,
    id: &str,
    cwd: &Path,
    launch: impl FnMut(&CommandSpec) -> Result<(), String>,
) -> PanelOutcome {
    open_configured_with(env, id, cwd, &PanelConfig::default(), launch)
}

fn open_configured_with(
    env: &TerminalEnv,
    id: &str,
    cwd: &Path,
    panel: &PanelConfig,
    mut launch: impl FnMut(&CommandSpec) -> Result<(), String>,
) -> PanelOutcome {
    let command = manual(env, id);
    let spec = match plan_configured_panel(env, id, cwd, panel) {
        PanelPlan::Manual { reason, command } => {
            return PanelOutcome {
                opened: false,
                command,
                warning: Some(reason),
            };
        }
        PanelPlan::Tmux(spec)
        | PanelPlan::WindowsTerminal(spec)
        | PanelPlan::NewWindow(spec)
        | PanelPlan::NativeSplit { command: spec, .. } => spec,
    };
    if let Err(error) = launch(&spec) {
        return PanelOutcome {
            opened: false,
            command,
            warning: Some(format!("Panel could not open: {error}")),
        };
    }
    let warning = spec
        .focus
        .as_ref()
        .and_then(|focus| launch(focus).err())
        .map(|e| format!("Panel opened but focus could not return: {e}"));
    PanelOutcome {
        opened: true,
        command,
        warning,
    }
}
fn execute(spec: &CommandSpec) -> Result<(), String> {
    #[cfg(windows)]
    if spec.detached {
        return launch_console(spec);
    }
    let mut command = Command::new(&spec.program);
    command.args(&spec.args).current_dir(&spec.cwd);
    if !spec.detached {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("{}: {e}", spec.program.display()))?;
    if spec.detached {
        return Ok(());
    }
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return if status.success() {
                Ok(())
            } else {
                Err(format!("{} exited {status}", spec.program.display()))
            };
        }
        if start.elapsed() > Duration::from_secs(15) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("terminal launch timed out after 15 seconds".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(any(windows, test))]
fn quote_windows(value: &OsStr) -> Result<String, String> {
    let text = value
        .to_str()
        .ok_or("console argument is not valid Unicode")?;
    if text.contains('\0') {
        return Err("console argument contains NUL".into());
    }
    let mut quoted = String::from("\"");
    let mut slashes = 0;
    for ch in text.chars() {
        if ch == '\\' {
            slashes += 1;
            continue;
        }
        quoted.extend(std::iter::repeat_n(
            '\\',
            if ch == '"' { slashes * 2 + 1 } else { slashes },
        ));
        slashes = 0;
        quoted.push(ch);
    }
    quoted.extend(std::iter::repeat_n('\\', slashes * 2));
    quoted.push('"');
    Ok(quoted)
}
#[cfg(windows)]
fn launch_console(spec: &CommandSpec) -> Result<(), String> {
    let application = spec
        .program
        .to_str()
        .ok_or("console host path is not Unicode")?;
    let cwd = spec
        .cwd
        .to_str()
        .ok_or("console directory is not Unicode")?;
    let command = std::iter::once(spec.program.as_os_str())
        .chain(spec.args.iter().map(OsString::as_os_str))
        .map(quote_windows)
        .collect::<Result<Vec<_>, _>>()?
        .join(" ");
    // std::Command supplies STARTF_USESTDHANDLES even with CREATE_NEW_CONSOLE.
    // conhost interprets those handles as ConPTY streams. The safe wrapper lets
    // us leave STARTUPINFO handles unset, without unsafe code in this workspace.
    let mut startup = winsafe::STARTUPINFO::default();
    let _process = winsafe::CreateProcess(
        Some(application),
        Some(&command),
        None,
        None,
        false,
        winsafe::co::CREATE::NEW_CONSOLE,
        &[],
        Some(cwd),
        &mut startup,
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Panel failures become visible fallback commands and never fail the workflow.
#[must_use]
pub fn open(root: &Path, id: &str, cwd: &Path) -> PanelOutcome {
    open_configured(root, id, cwd, &PanelConfig::default(), true)
}

pub(crate) fn open_configured(
    root: &Path,
    id: &str,
    cwd: &Path,
    panel: &PanelConfig,
    explicit: bool,
) -> PanelOutcome {
    match TerminalEnv::current(root.into()) {
        Ok(env) if !explicit && !panel.auto_open => PanelOutcome {
            opened: false,
            command: manual_for(
                &env,
                id,
                if panel.preferred == PanelPreference::Web {
                    "ui"
                } else {
                    "watch"
                },
            ),
            warning: None,
        },
        Ok(env) => open_configured_with(&env, id, cwd, panel, execute),
        Err(error) => PanelOutcome {
            opened: false,
            command: format!("codex-wf watch {id}"),
            warning: Some(error),
        },
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Pure native argument encoding assertions.
    #[test]
    fn windows_quotes_preserve_quotes_backslashes_empty_and_unicode() {
        use super::quote_windows;
        use std::ffi::OsStr;
        assert_eq!(quote_windows(OsStr::new("")).unwrap(), "\"\"");
        assert_eq!(
            quote_windows(OsStr::new("C:\\café space\\")).unwrap(),
            "\"C:\\café space\\\\\""
        );
        assert_eq!(
            quote_windows(OsStr::new("say \"hi\"")).unwrap(),
            "\"say \\\"hi\\\"\""
        );
        assert!(quote_windows(OsStr::new("bad\0argument")).is_err());
    }
}
