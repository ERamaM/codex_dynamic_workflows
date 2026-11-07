use crate::{
    commands,
    control::{self, ControlCommand},
    runner::{self, RunConfig},
};
use clap::{Parser, Subcommand};
use std::{path::PathBuf, sync::Arc};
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
    Uninstall,
    Doctor,
    Mcp,
    Run {
        script: PathBuf,
        #[arg(long, default_value = "null")]
        args: String,
        #[arg(long)]
        cwd: Option<PathBuf>,
        #[arg(long)]
        budget: Option<u64>,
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
        Command::Uninstall => {
            let report = commands::uninstall(&commands::InstallPaths::current(root)?)?;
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
        Command::Watcher { id } => commands::watcher::run_current(&root, &id).await?,
        Command::Clean {
            older_than,
            dry_run: _,
            apply,
        } => clean_cli(&root, older_than, apply)?,
        Command::Run {
            script,
            args,
            cwd,
            budget,
            yes,
        } => run_cli(&root, &script, &args, cwd, budget, yes)?,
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
        Command::List => {
            for dir in commands::list_runs(&root)? {
                println!(
                    "{}\t{}",
                    commands::run_id(&dir)?,
                    runner::status(&dir)?.status
                );
            }
        }
        Command::Watch { run_id, state_root } => {
            commands::watch::run(state_root.as_deref().unwrap_or(&root), run_id.as_deref()).await?;
        }
        Command::Status { run_id } => {
            let dir = commands::select_run(&root, run_id.as_deref())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&runner::status(&dir)?).map_err(|e| e.to_string())?
            );
        }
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
    yes: bool,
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
    commands::approve(&prepared.preview, yes)?;
    let pending = service.take(
        &prepared.token,
        &prepared.preview,
        std::time::Instant::now(),
    )?;
    let id = pending.launch(true, commands::launch_runner)?;
    println!("{id}");
    Ok(())
}

fn run_cli(
    root: &std::path::Path,
    script: &std::path::Path,
    args: &str,
    cwd: Option<PathBuf>,
    budget: Option<u64>,
    yes: bool,
) -> Result<(), String> {
    let source_path = script.canonicalize().map_err(|e| e.to_string())?;
    let source = std::fs::read_to_string(&source_path).map_err(|e| e.to_string())?;
    let cwd = cwd
        .unwrap_or(std::env::current_dir().map_err(|e| e.to_string())?)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let mut cfg = RunConfig::new(
        cwd,
        serde_json::from_str(args).map_err(|e| format!("invalid --args JSON: {e}"))?,
        budget,
    );
    cfg.source_path = Some(source_path);
    let dir = commands::prepare_run(root, &source, &cfg)?;
    commands::approve(&commands::preview(&dir, false)?, yes)?;
    commands::launch_runner(&dir)?;
    println!("{}", commands::run_id(&dir)?);
    Ok(())
}
