use crate::{
    commands,
    control::{self, ControlCommand},
    runner::{self, RunConfig},
};
use clap::{Parser, Subcommand};
use std::{path::PathBuf, sync::Arc};
use wf_core::AgentBackend;
use wf_store::state_root;

#[derive(Debug, Parser)]
#[command(version, about = "Background JavaScript workflows for Codex")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}
#[derive(Debug, Subcommand)]
pub enum Command {
    Install,
    Uninstall {
        #[arg(long)]
        purge: bool,
    },
    Doctor,
    Mcp,
    /// Start a native Codex frontend whose monitors and loops stop when it closes.
    Session {
        #[arg(long)]
        cwd: Option<PathBuf>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long, default_value="read-only", value_parser=["read-only","workspace-write"])]
        sandbox: String,
        prompt: Option<String>,
    },
    Run {
        #[arg(required_unless_present = "name", conflicts_with = "name")]
        script: Option<PathBuf>,
        #[arg(long, required_unless_present = "script", conflicts_with = "script")]
        name: Option<String>,
        #[arg(long, default_value = "null")]
        args: String,
        #[arg(long)]
        cwd: Option<PathBuf>,
        #[arg(long)]
        budget: Option<u64>,
        /// Compatibility option; workflows always start directly without a prompt.
        #[arg(long)]
        yes: bool,
    },
    #[command(hide = true)]
    Runner {
        run_id: String,
    },
    #[command(hide = true)]
    Watcher {
        id: String,
    },
    #[command(hide = true)]
    Notify {
        id: String,
    },
    #[command(hide = true)]
    SessionServer {
        id: String,
    },
    Status {
        run_id: Option<String>,
    },
    List,
    /// Preview old runs; deletion requires --apply. Active runs and retained worktrees are preserved.
    Clean {
        #[arg(long, default_value_t = 30)]
        older_than: u64,
        #[arg(long, conflicts_with = "apply")]
        dry_run: bool,
        #[arg(long)]
        apply: bool,
    },
    Watch {
        run_id: Option<String>,
        #[arg(long)]
        state_root: Option<PathBuf>,
    },
    Stop {
        run_id: Option<String>,
    },
    Pause {
        run_id: Option<String>,
    },
    Continue {
        run_id: Option<String>,
    },
    Resume {
        run_id: Option<String>,
        #[arg(long)]
        force: bool,
        /// Compatibility option; resumption starts directly without a prompt.
        #[arg(long)]
        yes: bool,
    },
}

/// # Errors
/// Reports validation, approval, runner or control failures.
pub async fn dispatch(cli: Cli) -> Result<(), String> {
    #[cfg(windows)]
    crate::process_env::prepare()?;
    let root = state_root().map_err(|e| e.to_string())?;
    match cli.command {
        Command::Install => {
            let paths = commands::InstallPaths::current(root.clone())?;
            let backend = wf_codex::CodexBackend {
                program: wf_codex::resolve_codex(&wf_codex::Env::current())?,
                cwd: std::env::current_dir().map_err(|e| e.to_string())?,
                run_dir: root,
            };
            let report = commands::install(&paths, &backend).await?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
            );
        }
        Command::Uninstall { purge } => {
            let report =
                commands::uninstall_with_purge(&commands::InstallPaths::current(root)?, purge)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
            );
        }
        Command::Doctor => {
            let report = commands::doctor_current(
                &commands::InstallPaths::current(root)?,
                &std::env::current_dir().map_err(|e| e.to_string())?,
            )
            .await;
            println!(
                "{}",
                serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
            );
            if !report.ok() {
                return Err("doctor found errors; see checks above".into());
            }
        }
        Command::Mcp => crate::mcp::serve(root).await?,
        Command::Session {
            cwd,
            model,
            sandbox,
            prompt,
        } => session_cli(&root, cwd, model, prompt, sandbox).await?,
        Command::Watcher { id } => commands::watcher::run_current(&root, &id).await?,
        Command::Notify { id } => crate::notify::run_current(&root, &id).await?,
        Command::SessionServer { id } => session_server_cli(&root, &id).await?,
        Command::Clean {
            older_than,
            dry_run: _,
            apply,
        } => clean_cli(&root, older_than, apply)?,
        Command::Run {
            script,
            name,
            args,
            cwd,
            budget,
            yes,
        } => run_cli(
            &root,
            script.as_deref(),
            name.as_deref(),
            &args,
            cwd,
            budget,
            yes,
        )?,
        Command::Runner { run_id } => {
            let dir = commands::select_run(&root, Some(&run_id))?;
            let cfg = RunConfig::load(&dir)?;
            let backend = wf_codex::CodexBackend {
                program: wf_codex::resolve_codex(&wf_codex::Env::current())?,
                cwd: cfg.cwd,
                run_dir: dir.path().into(),
            };
            runner::execute(dir, Arc::new(backend)).await?;
        }
        Command::List => print_list(&root)?,
        Command::Watch { run_id, state_root } => {
            commands::watch::run(state_root.as_deref().unwrap_or(&root), run_id.as_deref()).await?;
        }
        Command::Status { run_id } => print_status(&root, run_id.as_deref())?,
        Command::Resume { run_id, force, yes } => resume_cli(&root, run_id.as_deref(), force, yes)?,
        Command::Stop { run_id } => print_control(&root, run_id, ControlCommand::Stop).await?,
        Command::Pause { run_id } => print_control(&root, run_id, ControlCommand::Pause).await?,
        Command::Continue { run_id } => {
            print_control(&root, run_id, ControlCommand::Continue).await?;
        }
    }
    Ok(())
}
fn clean_cli(root: &std::path::Path, days: u64, apply: bool) -> Result<(), String> {
    let seconds = days.checked_mul(86400).ok_or("cleanup age overflows")?;
    let options = commands::CleanOptions {
        older_than: std::time::Duration::from_secs(seconds),
        apply,
        now: std::time::SystemTime::now(),
    };
    let report = commands::clean_runs(root, &options)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
    );
    Ok(())
}
async fn print_control(
    root: &std::path::Path,
    id: Option<String>,
    cmd: ControlCommand,
) -> Result<(), String> {
    if let Some(id) = &id
        && commands::watcher::WatchPaths::open(root, id)?
            .spec()
            .is_file()
    {
        if cmd != ControlCommand::Stop {
            return Err("monitors accept stop only".into());
        }
        commands::watcher::request_stop(root, id)?;
        println!("stop requested for {id}");
        return Ok(());
    }
    let dir = commands::select_run(root, id.as_deref())?;
    println!("{}", control::send(&dir, &cmd).await?);
    Ok(())
}

fn resume_cli(
    root: &std::path::Path,
    run_id: Option<&str>,
    force: bool,
    _yes: bool,
) -> Result<(), String> {
    let dir = commands::select_run(root, run_id)?;
    let mut service = crate::mcp::WorkflowService::new(root.into());
    let request = crate::mcp::PrepareRequest {
        script: None,
        script_path: None,
        name: None,
        args: None,
        cwd: None,
        budget: None,
        resume_from: Some(commands::run_id(&dir)?),
        force,
    };
    let prepared = service.prepare(request)?;
    commands::show_preview(&prepared.preview)?;
    let pending = service.take(
        &prepared.token,
        &prepared.preview,
        std::time::Instant::now(),
    )?;
    let id = pending.launch(commands::launch_runner)?;
    println!("{id}");
    Ok(())
}

fn run_cli(
    root: &std::path::Path,
    script: Option<&std::path::Path>,
    name: Option<&str>,
    args: &str,
    cwd: Option<PathBuf>,
    budget: Option<u64>,
    _yes: bool,
) -> Result<(), String> {
    let cwd = cwd
        .unwrap_or(std::env::current_dir().map_err(|e| e.to_string())?)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let (source, source_path, origin) = if let Some(script) = script {
        let path = script.canonicalize().map_err(|e| e.to_string())?;
        let source = wf_store::WorkflowSourceRef::File(path.clone())
            .read_text()
            .map_err(|e| e.to_string())?;
        (source, Some(path), None)
    } else if let Some(name) = name {
        let saved = wf_store::Workflows::new(root.into())
            .find(&cwd)
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|saved| saved.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("saved workflow not found: {name}"))?;
        (
            saved.source.read_text().map_err(|e| e.to_string())?,
            saved.source.file_path().map(PathBuf::from),
            Some(saved.origin()),
        )
    } else {
        return Err("provide a script or --name".into());
    };
    let mut cfg = RunConfig::new(
        cwd,
        serde_json::from_str(args).map_err(|e| format!("invalid --args JSON: {e}"))?,
        budget,
    );
    cfg.source_path = source_path;
    cfg.source_origin = origin;
    let dir = commands::prepare_run(root, &source, &cfg)?;
    commands::show_preview(&commands::preview(&dir, false)?)?;
    commands::launch_runner(&dir)?;
    println!("{}", commands::run_id(&dir)?);
    Ok(())
}

async fn session_cli(
    root: &std::path::Path,
    cwd: Option<PathBuf>,
    model: Option<String>,
    prompt: Option<String>,
    sandbox: String,
) -> Result<(), String> {
    let home = commands::InstallPaths::current(root.into())?.codex_home;
    let cwd = cwd
        .unwrap_or(std::env::current_dir().map_err(|e| e.to_string())?)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let backend = Arc::new(wf_codex::CodexBackend {
        program: wf_codex::resolve_codex(&wf_codex::Env::current())?,
        cwd: cwd.clone(),
        run_dir: root.into(),
    });
    commands::session::require_host_version(
        &backend.manage(wf_core::BackendRequest::Version).await?,
    )?;
    commands::session::run(
        root,
        &home,
        commands::session::SessionOptions {
            cwd,
            model,
            prompt,
            sandbox,
        },
        backend,
    )
    .await
}

fn print_list(root: &std::path::Path) -> Result<(), String> {
    for dir in commands::list_runs(root)? {
        println!(
            "{}\t{}",
            commands::run_id(&dir)?,
            runner::status(&dir)?.status
        );
    }
    for paths in commands::watcher::list(root)? {
        println!(
            "{}\t{}",
            paths.id(),
            commands::watcher::status(root, paths.id())?.status
        );
    }
    Ok(())
}
fn print_status(root: &std::path::Path, id: Option<&str>) -> Result<(), String> {
    let value = if let Some(id) = id.filter(|id| {
        commands::watcher::WatchPaths::open(root, id).is_ok_and(|paths| paths.spec().is_file())
    }) {
        commands::watcher::details(root, id)?
    } else {
        serde_json::to_value(runner::status(&commands::select_run(root, id)?)?)
            .map_err(|e| e.to_string())?
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?
    );
    Ok(())
}

async fn session_server_cli(root: &std::path::Path, id: &str) -> Result<(), String> {
    let backend = Arc::new(wf_codex::CodexBackend {
        program: wf_codex::resolve_codex(&wf_codex::Env::current())?,
        cwd: std::env::current_dir().map_err(|e| e.to_string())?,
        run_dir: root.join("sessions").join(id),
    });
    commands::session::serve_server(root, id, backend).await
}
