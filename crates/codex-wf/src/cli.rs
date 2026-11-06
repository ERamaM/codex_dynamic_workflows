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
    Status {
        run_id: Option<String>,
    },
    List,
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
        Command::Mcp => crate::mcp::serve(root).await?,
        Command::Run {
            script,
            args,
            cwd,
            budget,
            yes,
        } => {
            let source_path = script.canonicalize().map_err(|e| e.to_string())?;
            let source = std::fs::read_to_string(&source_path).map_err(|e| e.to_string())?;
            let cwd = cwd
                .unwrap_or(std::env::current_dir().map_err(|e| e.to_string())?)
                .canonicalize()
                .map_err(|e| e.to_string())?;
            let mut cfg = RunConfig::new(
                cwd,
                serde_json::from_str(&args).map_err(|e| format!("invalid --args JSON: {e}"))?,
                budget,
            );
            cfg.source_path = Some(source_path);
            let dir = commands::prepare_run(&root, &source, &cfg)?;
            commands::approve(&commands::preview(&dir, false)?, yes)?;
            commands::launch_runner(&dir)?;
            println!("{}", commands::run_id(&dir)?);
        }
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
        Command::Resume { run_id, force, yes } => {
            let dir = commands::select_run(&root, run_id.as_deref())?;
            commands::validate_resume(&dir, force)?;
            let cfg = RunConfig::load(&dir)?;
            let edited = cfg
                .source_path
                .as_ref()
                .map(|path| std::fs::read_to_string(path).map_err(|e| e.to_string()))
                .transpose()?;
            if let Some(source) = &edited {
                wf_engine::parse_script(source).map_err(|e| e.to_string())?;
            }
            // Approval uses the candidate revision's metadata, then the journal retains each revision.
            if let Some(source) = edited {
                let meta = wf_engine::parse_script(&source)
                    .map_err(|e| e.to_string())?
                    .meta;
                std::fs::write(dir.script_path(), source).map_err(|e| e.to_string())?;
                runner::write_json(&dir.path().join("meta.json"), &meta)?;
            }
            commands::approve(&commands::preview(&dir, true)?, yes)?;
            commands::launch_runner(&dir)?;
            println!("{}", commands::run_id(&dir)?);
        }
        Command::Stop { run_id } => print_control(&root, run_id, ControlCommand::Stop).await?,
        Command::Pause { run_id } => print_control(&root, run_id, ControlCommand::Pause).await?,
        Command::Continue { run_id } => {
            print_control(&root, run_id, ControlCommand::Continue).await?;
        }
    }
    Ok(())
}
async fn print_control(
    root: &std::path::Path,
    id: Option<String>,
    cmd: ControlCommand,
) -> Result<(), String> {
    let dir = commands::select_run(root, id.as_deref())?;
    println!("{}", control::send(&dir, &cmd).await?);
    Ok(())
}
