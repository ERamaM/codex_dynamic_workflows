use crate::{
    commands,
    control::{self, ControlCommand},
    runner::{self, RunConfig},
};
use clap::{Parser, Subcommand};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};
use wf_core::HostAdminBackend;
use wf_store::state_root;

#[derive(Debug, Parser)]
#[command(version, about = "Background JavaScript workflows for Codex")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}
#[derive(Debug, Subcommand)]
// Clap builds a single top-level command per process, without per-item allocations.
#[allow(clippy::large_enum_variant)]
pub enum Command {
    Install {
        /// Install a local plugin bundle in this explicit directory instead of editing config.toml.
        #[arg(long, alias = "plugin-dir", value_name = "DIR")]
        plugin: Option<PathBuf>,
    },
    Uninstall {
        #[arg(long)]
        purge: bool,
    },
    Doctor {
        /// Emit the offline integration inventory as JSON without running Codex.
        #[arg(long)]
        integration_json: bool,
        /// Import a bounded synthetic tools/list inventory JSON for offline comparison.
        #[arg(long, value_name = "FILE", requires = "integration_json")]
        integration_input: Option<PathBuf>,
    },
    Mcp {
        /// Expose monitor and loop tools even when no hosted session was detected.
        #[arg(long)]
        enable_watch_tools: bool,
    },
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
    /// Open Codex in this terminal. F8 opens the project workflow panel, q returns.
    Shell {
        /// Absolute Python 3 executable. Windows needs pywinpty.
        #[arg(long)]
        python: Option<PathBuf>,
        /// Resume a specific Codex conversation.
        #[arg(long)]
        resume: Option<uuid::Uuid>,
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
        #[arg(long, value_enum)]
        budget_mode: Option<CliBudgetMode>,
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..=16))]
        max_concurrent: Option<u64>,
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
        #[arg(long)]
        older_than: Option<u64>,
        #[arg(long, conflicts_with = "apply")]
        dry_run: bool,
        #[arg(long)]
        apply: bool,
    },
    Watch {
        run_id: Option<String>,
        /// Restrict discovery to direct workflows in this directory and Codex profile.
        #[arg(long, conflicts_with = "run_id")]
        project: bool,
        #[arg(long)]
        state_root: Option<PathBuf>,
    },
    /// Serve a local browser dashboard for a run.
    Ui {
        run_id: Option<String>,
        #[arg(long, default_value_t = 0)]
        port: u16,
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
    /// Inspect one live agent by stable identity and generation.
    InspectAgent {
        run_id: String,
        agent_id: String,
        #[arg(value_parser = parse_generation)]
        generation: u32,
    },
    /// Stop one live agent without stopping its siblings.
    StopAgent {
        run_id: String,
        agent_id: String,
        #[arg(value_parser = parse_generation)]
        generation: u32,
    },
    /// Restart one live agent, optionally with explicit validated overrides.
    RestartAgent {
        run_id: String,
        agent_id: String,
        #[arg(value_parser = parse_generation)]
        generation: u32,
        /// Model override applied only to this restart.
        #[arg(long = "model-override", alias = "model")]
        model_override: Option<String>,
        /// Reasoning effort override applied only to this restart.
        #[arg(long = "effort-override", alias = "effort")]
        effort_override: Option<String>,
    },
    /// Send steering text to one live agent generation.
    SteerAgent {
        run_id: String,
        agent_id: String,
        #[arg(value_parser = parse_generation)]
        generation: u32,
        /// Nonempty steering message of at most 8192 UTF-8 bytes.
        message: String,
    },
    Resume(ResumeOptions),
    /// List checkpoints, preview a rewind, start a fork or compare two runs.
    Checkpoint {
        #[command(subcommand)]
        command: CheckpointCommand,
    },
    /// Discover, export, verify, install and roll back versioned workflow packages.
    Catalog {
        #[command(subcommand)]
        command: Box<CatalogCommand>,
    },
    /// Preview or apply a checkpoint using an explicit preview hash.
    Rewind(RewindOptions),
    /// Start a new execution inheriting immutable references and valid results.
    ForkRun {
        /// Parent run to fork from.
        run_id: String,
    },
    /// Compare two executions by evidence, tasks, models, cost and changes.
    CompareRuns {
        run_id: String,
        other_run_id: String,
    },
    /// Manage explicit channel subscriptions, bounded file polling and authorized rules.
    #[command(alias = "channel")]
    Channels {
        /// Absolute canonical repository path; defaults to the current directory.
        #[arg(long, global = true, value_name = "DIR", alias = "repo")]
        project: Option<PathBuf>,
        #[command(subcommand)]
        command: ChannelsCommand,
    },
    /// Inspect local efficiency, compare A/B fixtures and manage opt-in history.
    Efficiency {
        #[command(subcommand)]
        command: EfficiencyCommand,
    },
    /// Check or apply the patch from a preserved agent worktree.
    Apply(ApplyOptions),
    /// Stage verified team task worktrees in a private temporary area without touching the user worktree.
    TeamStage {
        run_id: String,
    },
    /// Print reusable sanitized args for the explicit ultracode workflow without running it.
    UltracodeTemplate {
        /// Request implement mode instead of review mode.
        #[arg(long)]
        implement: bool,
        /// Write the template to a new file instead of printing only.
        #[arg(long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
}

fn parse_generation(value: &str) -> Result<u32, String> {
    let generation = value
        .parse::<u32>()
        .map_err(|_| "generation must be a positive integer".to_owned())?;
    if generation == 0 {
        return Err("generation must be at least 1".into());
    }
    Ok(generation)
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum CliBudgetMode {
    Effective,
    Gross,
}

impl From<CliBudgetMode> for wf_core::config::BudgetMode {
    fn from(value: CliBudgetMode) -> Self {
        match value {
            CliBudgetMode::Effective => Self::Effective,
            CliBudgetMode::Gross => Self::Gross,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum CatalogExportKind {
    /// Canonical uncompressed deterministic workflow package (.wfpkg).
    Package,
    /// M15-compatible local plugin directory.
    Plugin,
    /// Self-contained platform distribution with the native binary and plugin.
    Platform,
    /// Reproducible local package index with hashes and origin.
    Index,
}

#[derive(Debug, Subcommand)]
#[allow(clippy::large_enum_variant)] // CLI-only parsed once; field names mirror flags for direct callers.
pub enum CatalogCommand {
    /// Search local and installed workflows without network access.
    Search {
        /// Optional free-text query.
        #[arg(long = "query", value_name = "TEXT")]
        query: Option<String>,
        /// Optional positional query text.
        #[arg(value_name = "TEXT", conflicts_with = "query")]
        query_text: Option<String>,
        /// Required workflow tag; may be repeated or comma-separated.
        #[arg(long = "tag", value_name = "TAG", value_delimiter = ',')]
        tag: Vec<String>,
        /// Filter by workflow origin.
        #[arg(long, value_name = "ORIGIN")]
        origin: Option<String>,
        /// Filter by sandbox permission.
        #[arg(long, value_name = "SANDBOX")]
        sandbox: Option<String>,
        /// Repository directory to search; defaults to the current directory.
        #[arg(long, value_name = "DIR")]
        cwd: Option<PathBuf>,
        /// Accepted for symmetry; output is always JSON.
        #[arg(long)]
        json: bool,
    },
    /// Export a deterministic package, M15 plugin, platform bundle or local index.
    Export {
        /// Local workflow file or directory source.
        #[arg(value_name = "SOURCE", num_args = 0..=1)]
        source: Vec<PathBuf>,
        /// Distribution kind.
        #[arg(long, value_enum, default_value = "package")]
        kind: CatalogExportKind,
        /// Output file or directory.
        #[arg(long, alias = "out", value_name = "PATH")]
        output: PathBuf,
        /// Package namespace.
        #[arg(long, value_name = "NAMESPACE")]
        namespace: Option<String>,
        /// Workflow/package name.
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        /// Exact package version.
        #[arg(long, value_name = "SEMVER")]
        version: Option<String>,
        /// Minimum compatible engine version.
        #[arg(long, value_name = "SEMVER")]
        min_engine: Option<String>,
        /// Package entry path relative to the package root.
        #[arg(long, value_name = "RELATIVE")]
        entry: Option<String>,
        /// JSON args schema, or @FILE containing JSON.
        #[arg(long, value_name = "JSON")]
        args_schema: Option<String>,
        /// Declared capability; may be repeated.
        #[arg(long = "capability", value_name = "CAPABILITY")]
        capability: Vec<String>,
        /// Declared sandbox permission.
        #[arg(long, value_name = "SANDBOX")]
        sandbox: Option<String>,
        /// Provenance declaration.
        #[arg(long, value_name = "TEXT")]
        provenance: Option<String>,
        /// Exact dependency as namespace/name=version.
        #[arg(long = "dependency", value_name = "ID=VERSION")]
        dependency: Vec<String>,
        /// Declared license.
        #[arg(long, value_name = "LICENSE")]
        license: Option<String>,
        /// Package description.
        #[arg(long, value_name = "TEXT")]
        description: Option<String>,
        /// Package tag; may be repeated.
        #[arg(long = "tag", value_name = "TAG")]
        tag: Vec<String>,
        /// JSON example args, or @FILE containing JSON.
        #[arg(long, value_name = "JSON")]
        example: Option<String>,
        /// Origin recorded in a local index.
        #[arg(long, value_name = "TEXT")]
        origin: Option<String>,
        /// Explicit `CODEX_HOME` used only to render plugin metadata.
        #[arg(long, value_name = "DIR")]
        codex_home: Option<PathBuf>,
        /// Explicit state root used only to render plugin metadata.
        #[arg(long, value_name = "DIR")]
        state_root: Option<PathBuf>,
    },
    /// Verify and inspect a local or allowlisted remote package.
    Inspect {
        /// Local package path or https URL.
        #[arg(value_name = "SOURCE", num_args = 1..=1)]
        source: Vec<String>,
        /// External pinned SHA-256 of the canonical package bytes.
        #[arg(long, alias = "checksum", value_name = "HEX")]
        sha256: Option<String>,
        /// Explicit opt-in required for https remote fetch.
        #[arg(long)]
        remote: bool,
        /// Ed25519 public key as lowercase hexadecimal.
        #[arg(
            long = "key-hex",
            alias = "public-key",
            alias = "key",
            value_name = "HEX"
        )]
        key_hex: Option<String>,
        /// Ed25519 signature as lowercase hexadecimal.
        #[arg(
            long = "signature-hex",
            alias = "signature",
            alias = "sig",
            value_name = "HEX"
        )]
        signature_hex: Option<String>,
        /// Extra explicitly allowlisted remote host.
        #[arg(long = "allow-host", value_name = "HOST")]
        allow_host: Vec<String>,
        /// Accepted for symmetry; output is always JSON.
        #[arg(long)]
        json: bool,
    },
    /// Validate and install a verified package.
    Install {
        /// Local package path or https URL.
        #[arg(value_name = "SOURCE", num_args = 1..=1)]
        source: Vec<String>,
        /// External pinned SHA-256 of the canonical package bytes.
        #[arg(long, alias = "checksum", value_name = "HEX")]
        sha256: Option<String>,
        /// Explicit opt-in required for https remote fetch.
        #[arg(long)]
        remote: bool,
        /// Ed25519 public key as lowercase hexadecimal.
        #[arg(
            long = "key-hex",
            alias = "public-key",
            alias = "key",
            value_name = "HEX"
        )]
        key_hex: Option<String>,
        /// Ed25519 signature as lowercase hexadecimal.
        #[arg(
            long = "signature-hex",
            alias = "signature",
            alias = "sig",
            value_name = "HEX"
        )]
        signature_hex: Option<String>,
        /// Extra explicitly allowlisted remote host.
        #[arg(long = "allow-host", value_name = "HOST")]
        allow_host: Vec<String>,
        /// Accepted for symmetry; output is always JSON.
        #[arg(long)]
        json: bool,
    },
    /// Install a verified newer package without expanding permissions.
    Update {
        /// Local package path or https URL.
        #[arg(value_name = "SOURCE", num_args = 1..=1)]
        source: Vec<String>,
        /// External pinned SHA-256 of the canonical package bytes.
        #[arg(long, alias = "checksum", value_name = "HEX")]
        sha256: Option<String>,
        /// Explicit opt-in required for https remote fetch.
        #[arg(long)]
        remote: bool,
        /// Ed25519 public key as lowercase hexadecimal.
        #[arg(
            long = "key-hex",
            alias = "public-key",
            alias = "key",
            value_name = "HEX"
        )]
        key_hex: Option<String>,
        /// Ed25519 signature as lowercase hexadecimal.
        #[arg(
            long = "signature-hex",
            alias = "signature",
            alias = "sig",
            value_name = "HEX"
        )]
        signature_hex: Option<String>,
        /// Extra explicitly allowlisted remote host.
        #[arg(long = "allow-host", value_name = "HOST")]
        allow_host: Vec<String>,
        /// Accepted for symmetry; output is always JSON.
        #[arg(long)]
        json: bool,
    },
    /// Restore the previously active version for a qualified workflow id.
    Rollback {
        /// Qualified namespace/name identifier.
        #[arg(value_name = "ID")]
        id: String,
    },
    /// Safely uninstall a qualified workflow id with active references checked.
    Uninstall {
        /// Qualified namespace/name identifier.
        #[arg(value_name = "ID")]
        id: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum CheckpointCommand {
    /// List checkpoints saved for a run.
    List {
        /// Run identifier.
        run_id: String,
    },
}

#[derive(Debug, clap::Args)]
pub struct ChannelSubscriptionOptions {
    /// Stable subscription identifier.
    #[arg(long, value_name = "ID")]
    pub id: String,
    /// Authorized source identifier.
    #[arg(long = "source-id", value_name = "ID")]
    pub source_id: String,
    /// Accepted event kind; repeat the flag or separate values with commas.
    #[arg(
        long = "kind",
        alias = "kinds",
        value_name = "KIND",
        required = true,
        value_delimiter = ','
    )]
    pub kinds: Vec<String>,
    /// Optional subject prefix filter.
    #[arg(long, value_name = "PREFIX")]
    pub filter: Option<String>,
    /// Expiration instant in UTC milliseconds since the Unix epoch.
    #[arg(long = "expires-at", value_name = "MS")]
    pub expires_at: u64,
}

#[derive(Debug, clap::Args)]
pub struct ChannelCreateOptions {
    #[command(flatten)]
    pub subscription: ChannelSubscriptionOptions,
    /// Only notify is accepted; workflow actions require authorize-rule.
    #[arg(long, default_value = "notify", value_name = "ACTION")]
    pub action: String,
}

#[derive(Debug, clap::Args)]
pub struct ChannelCursorOptions {
    /// Cursor value, alternative to the positional value.
    #[arg(long = "cursor", value_name = "CURSOR", conflicts_with = "positional")]
    pub cursor: Option<u64>,
    /// Cursor value.
    #[arg(value_name = "CURSOR", conflicts_with = "cursor")]
    pub positional: Option<u64>,
}

#[derive(Debug, clap::Args)]
pub struct ChannelPollFileOptions {
    /// Authorized source identifier; alternative to positional `SOURCE_ID`.
    #[arg(long = "source-id", value_name = "ID")]
    pub source_id: Option<String>,
    /// Repo-relative path; alternative to positional `RELATIVE`.
    #[arg(long = "relative", alias = "path", value_name = "PATH")]
    pub relative: Option<String>,
    /// Positional `SOURCE_ID RELATIVE` alternative to the named flags.
    #[arg(value_name = "ARG", num_args = 0..=2, conflicts_with_all = ["source_id", "relative"])]
    pub positional: Vec<String>,
}

#[derive(Debug, clap::Args)]
pub struct ChannelAuthorizeRuleOptions {
    #[command(flatten)]
    pub subscription: ChannelSubscriptionOptions,
    /// Already authorized workflow name or source.
    #[arg(long, value_name = "WORKFLOW")]
    pub workflow: String,
    /// Content digest bound to the authorized workflow.
    #[arg(long, value_name = "DIGEST")]
    pub digest: String,
    /// Explicit sandbox ceiling for the authorized workflow.
    #[arg(long, default_value = "read-only", value_name = "SANDBOX")]
    pub sandbox: String,
    /// Typed JSON arguments for the authorized workflow.
    #[arg(long, default_value = "null", value_name = "JSON")]
    pub args: String,
}

#[derive(Debug, clap::Args)]
pub struct ChannelTriggerOptions {
    /// Subscription identifier to trigger from its pending event.
    #[arg(value_name = "ID")]
    pub id: String,
    #[command(flatten)]
    pub cursor: ChannelCursorOptions,
}

#[derive(Debug, Subcommand)]
pub enum ChannelsCommand {
    /// Create a notify-only channel subscription.
    Create(ChannelCreateOptions),
    /// List channel subscriptions for this local destination.
    List,
    /// Pause one channel subscription.
    Pause {
        #[arg(value_name = "ID")]
        id: String,
    },
    /// Resume one channel subscription.
    Resume {
        #[arg(value_name = "ID")]
        id: String,
    },
    /// Delete one channel subscription.
    Delete {
        #[arg(value_name = "ID")]
        id: String,
    },
    /// Inspect pending channel events after an optional cursor.
    Pending(ChannelCursorOptions),
    /// Acknowledge a delivered channel event by cursor.
    Ack(ChannelCursorOptions),
    /// Inspect failed channel events after an optional cursor.
    Failures(ChannelCursorOptions),
    /// Replay a notification event by cursor without launching ambiguous actions.
    Replay(ChannelCursorOptions),
    /// Poll one bounded repository file through the supplied source adapter.
    PollFile(ChannelPollFileOptions),
    /// Explicitly bind a subscription filter to an already authorized workflow.
    AuthorizeRule(ChannelAuthorizeRuleOptions),
    /// Trigger one pending event after revalidating an authorized rule.
    Trigger(ChannelTriggerOptions),
}

#[derive(Debug, Subcommand)]
pub enum EfficiencyCommand {
    /// Inspect one local run's events and usage without raw content.
    Inspect { run_id: Option<String> },
    /// Compare base and candidate policies on paired fixture snapshots.
    Experiment {
        /// Experiment input JSON file.
        input: PathBuf,
    },
    /// Manage explicit opt-in local experiment history.
    History {
        #[command(subcommand)]
        command: EfficiencyHistoryCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum EfficiencyHistoryCommand {
    /// Append aggregate metrics only after explicit opt-in.
    Record {
        /// Experiment input JSON file.
        input: PathBuf,
        /// Explicitly opt in to local history recording.
        #[arg(long)]
        opt_in: bool,
    },
    /// List local opt-in history entries.
    List,
    /// Print local history recommendations without changing preferences.
    Recommend {
        /// Restrict recommendations to one role label.
        #[arg(long)]
        role: Option<String>,
    },
    /// Delete all local efficiency history explicitly.
    #[command(alias = "clear")]
    Delete,
}

#[derive(Debug, clap::Args)]
#[command(
    group(
        clap::ArgGroup::new("rewind_mode")
            .required(true)
            .multiple(false)
            .args(["preview", "apply"])
    ),
    group(
        clap::ArgGroup::new("rewind_target")
            .required(true)
            .multiple(false)
            .args(["checkpoint", "checkpoint_flag"])
    )
)]
pub struct RewindOptions {
    /// Run to inspect or restore.
    pub run_id: String,
    /// Checkpoint identifier.
    pub checkpoint: Option<String>,
    /// Checkpoint identifier, alternative to the positional value.
    #[arg(long = "checkpoint", value_name = "CHECKPOINT")]
    pub checkpoint_flag: Option<String>,
    /// Show the preview and its hash without writing files.
    #[arg(long)]
    pub preview: bool,
    /// Apply a previewed checkpoint with its exact preview hash.
    #[arg(long, requires = "preview_hash")]
    pub apply: bool,
    /// Exact preview hash returned by --preview.
    #[arg(long = "preview-hash", value_name = "HASH", requires = "apply")]
    pub preview_hash: Option<String>,
}

#[derive(Debug, clap::Args)]
pub struct ApplyOptions {
    run_id: String,
    agent_id: String,
    /// Check that the patch applies without modifying the destination.
    #[arg(long)]
    check: bool,
    /// Permit a dirty destination if the patch still applies cleanly.
    #[arg(long)]
    force: bool,
}

#[derive(Debug, clap::Args)]
#[allow(clippy::struct_excessive_bools)] // Independent CLI switches, including the compatible --yes.
pub struct ResumeOptions {
    run_id: Option<String>,
    #[arg(long)]
    force: bool,
    /// Re-evaluate repository reads against the current worktree.
    #[arg(long)]
    invalidate_repo: bool,
    /// Re-run these agents and the dependent suffix of the journal.
    #[arg(long = "rerun", value_delimiter = ',')]
    rerun_agents: Vec<String>,
    /// Model override for the selected --rerun agent.
    #[arg(long = "model")]
    model_override: Option<String>,
    /// Reasoning effort override for the selected --rerun agent.
    #[arg(long = "effort")]
    effort_override: Option<String>,
    /// Re-run this phase and later work.
    #[arg(long)]
    from_phase: Option<String>,
    #[arg(long, value_enum)]
    budget_mode: Option<CliBudgetMode>,
    /// Bind read-only cache keys to the current Git state.
    #[arg(long)]
    invalidate_on_git_change: bool,
    /// Compatibility option; resumption starts directly without a prompt.
    #[arg(long)]
    yes: bool,
}

/// # Errors
/// Reports validation, approval, runner or control failures.
pub async fn dispatch(cli: Cli) -> Result<(), String> {
    #[cfg(windows)]
    if !matches!(cli.command, Command::Session { .. } | Command::Shell { .. }) {
        crate::process_env::prepare()?;
    }
    if let Command::UltracodeTemplate { implement, output } = &cli.command {
        return ultracode_template_cli(*implement, output.as_deref());
    }
    let root = state_root().map_err(|e| e.to_string())?;
    if dispatch_agent_control(&root, &cli.command).await? {
        return Ok(());
    }
    // Keep the combined command future off the small Windows main stack.
    Box::pin(dispatch_command(root, cli.command)).await
}

fn print_command_json(value: &impl serde::Serialize) -> Result<(), String> {
    println!(
        "{}",
        serde_json::to_string_pretty(value).map_err(|error| error.to_string())?
    );
    Ok(())
}

async fn dispatch_command(root: std::path::PathBuf, command: Command) -> Result<(), String> {
    match command {
        Command::Install { plugin } => install_cli(root, plugin).await?,
        Command::Uninstall { purge } => {
            let report =
                commands::uninstall_with_purge(&commands::InstallPaths::current(root)?, purge)?;
            print_command_json(&report)?;
        }
        Command::Doctor {
            integration_json,
            integration_input,
        } => doctor_cli(root, integration_json, integration_input).await?,
        Command::Mcp { enable_watch_tools } => crate::mcp::serve(root, enable_watch_tools).await?,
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
            budget_mode,
            max_concurrent,
            yes: _,
        } => {
            run_cli(
                &root,
                RunOptions {
                    script,
                    name,
                    args,
                    cwd,
                    budget,
                    budget_mode,
                    max_concurrent,
                },
            )?;
        }
        Command::Runner { run_id } => runner_cli(&root, &run_id).await?,
        Command::List => print_list(&root)?,
        Command::Shell { python, resume } => shell_cli(&root, python, resume)?,
        Command::Watch {
            run_id,
            project,
            state_root,
        } => watch_cli(state_root.unwrap_or(root), run_id, project).await?,
        Command::Ui {
            run_id,
            port,
            state_root,
        } => {
            commands::ui::run(&state_root.unwrap_or(root), run_id.as_deref(), port).await?;
        }
        Command::Status { run_id } => print_status(&root, run_id.as_deref())?,
        Command::Resume(options) => resume_cli(&root, &options)?,
        Command::Catalog { command } => {
            print_command_json(&commands::catalog::execute(&root, &command)?)?;
        }
        Command::Checkpoint {
            command: CheckpointCommand::List { run_id },
        } => checkpoint_list_cli(&root, &run_id)?,
        Command::Rewind(options) => rewind_cli(&root, &options)?,
        Command::ForkRun { run_id } => fork_run_cli(&root, &run_id)?,
        Command::CompareRuns {
            run_id,
            other_run_id,
        } => compare_runs_cli(&root, &run_id, &other_run_id)?,
        Command::Channels { project, command } => {
            channels_cli(&root, project.as_deref(), &command)?;
        }
        Command::Efficiency { command } => efficiency_cli(&root, &command)?,
        Command::Apply(options) => apply_cli(root, options).await?,
        Command::TeamStage { run_id } => team_stage_cli(root, run_id).await?,
        Command::Stop { run_id } => print_control(&root, run_id, ControlCommand::Stop).await?,
        Command::Pause { run_id } => print_control(&root, run_id, ControlCommand::Pause).await?,
        Command::Continue { run_id } => {
            print_control(&root, run_id, ControlCommand::Continue).await?;
        }
        Command::InspectAgent { .. }
        | Command::StopAgent { .. }
        | Command::RestartAgent { .. }
        | Command::UltracodeTemplate { .. }
        | Command::SteerAgent { .. } => {}
    }
    Ok(())
}

async fn dispatch_agent_control(root: &std::path::Path, command: &Command) -> Result<bool, String> {
    let (run_id, control_command) = if let Command::InspectAgent {
        run_id,
        agent_id,
        generation,
    } = command
    {
        (
            run_id,
            ControlCommand::InspectAgent {
                id: agent_id.clone(),
                generation: *generation,
            },
        )
    } else if let Command::StopAgent {
        run_id,
        agent_id,
        generation,
    } = command
    {
        (
            run_id,
            ControlCommand::StopAgent {
                id: agent_id.clone(),
                generation: *generation,
            },
        )
    } else if let Command::RestartAgent {
        run_id,
        agent_id,
        generation,
        model_override,
        effort_override,
    } = command
    {
        (
            run_id,
            ControlCommand::RestartAgent {
                id: agent_id.clone(),
                generation: *generation,
                model_override: model_override.clone(),
                effort_override: effort_override.clone(),
            },
        )
    } else if let Command::SteerAgent {
        run_id,
        agent_id,
        generation,
        message,
    } = command
    {
        (
            run_id,
            ControlCommand::SteerAgent {
                id: agent_id.clone(),
                generation: *generation,
                message: message.clone(),
            },
        )
    } else {
        return Ok(false);
    };
    crate::mcp::validate_agent_command(&control_command)?;
    if run_id.trim().is_empty() {
        return Err("run_id must be nonempty".into());
    }
    let dir = commands::select_run(root, Some(run_id))?;
    let value = control::send(&dir, &control_command).await?;
    println!(
        "{}",
        serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?
    );
    Ok(true)
}
async fn runner_cli(root: &std::path::Path, run_id: &str) -> Result<(), String> {
    let dir = commands::select_run(root, Some(run_id))?;
    let cfg = RunConfig::load(&dir)?;
    let backend = wf_codex::CodexBackend {
        program: wf_codex::resolve_codex(&wf_codex::Env::current())?,
        cwd: cfg.cwd,
        run_dir: dir.path().into(),
    };
    runner::execute_native(dir, backend).await.map(|_| ())
}

async fn doctor_cli(
    root: PathBuf,
    integration_json: bool,
    integration_input: Option<PathBuf>,
) -> Result<(), String> {
    if integration_json {
        let paths = commands::InstallPaths::current(root)?;
        let inventory = commands::integration_inventory_file(&paths, integration_input.as_deref())?;
        println!(
            "{}",
            serde_json::to_string_pretty(&inventory).map_err(|e| e.to_string())?
        );
        return Ok(());
    }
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
    Ok(())
}

fn clean_cli(root: &std::path::Path, days: Option<u64>, apply: bool) -> Result<(), String> {
    let days = if let Some(days) = days {
        days
    } else {
        wf_store::config::load_global(root)?
            .retention
            .clean_days()
            .ok_or("retention is disabled; specify --older-than to clean runs")?
    };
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
        && commands::watcher::WatchPaths::open(root, id).is_ok_and(|paths| paths.spec().is_file())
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

async fn apply_cli(root: PathBuf, options: ApplyOptions) -> Result<(), String> {
    let message = tokio::task::spawn_blocking(move || {
        commands::apply::apply(
            &root,
            &options.run_id,
            &options.agent_id,
            options.check,
            options.force,
        )
    })
    .await
    .map_err(|e| e.to_string())??;
    println!("{message}");
    Ok(())
}

async fn team_stage_cli(root: PathBuf, run_id: String) -> Result<(), String> {
    let report = tokio::task::spawn_blocking(move || commands::team::stage(&root, &run_id))
        .await
        .map_err(|e| e.to_string())??;
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn ultracode_template_cli(implement: bool, output: Option<&Path>) -> Result<(), String> {
    let template = serde_json::json!({
        "goal": "Describe the goal",
        "scope": ["."],
        "constraints": [],
        "acceptance": ["Describe the acceptance criteria"],
        "mode": if implement { "implement" } else { "review" },
    });
    let mut text = serde_json::to_string_pretty(&template).map_err(|error| error.to_string())?;
    text.push('\n');
    if let Some(path) = output {
        write_new_template(path, &text)?;
    }
    print!("{text}");
    Ok(())
}

fn write_new_template(path: &Path, text: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.is_dir() {
        return Err(format!(
            "output parent directory does not exist: {}",
            parent.display()
        ));
    }
    wf_store::refuse_links(path).map_err(|error| error.to_string())?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| format!("cannot create output file {}: {error}", path.display()))?;
    file.write_all(text.as_bytes())
        .map_err(|error| format!("cannot write output file {}: {error}", path.display()))?;
    file.sync_all()
        .map_err(|error| format!("cannot sync output file {}: {error}", path.display()))?;
    Ok(())
}

fn resume_cli(root: &std::path::Path, options: &ResumeOptions) -> Result<(), String> {
    let dir = commands::select_run(root, options.run_id.as_deref())?;
    let request = crate::mcp::RunWorkflowRequest {
        script: None,
        script_path: None,
        name: None,
        args: None,
        cwd: None,
        budget: None,
        resume_from: Some(commands::run_id(&dir)?),
        force: options.force,
        invalidate_repo: options.invalidate_repo,
        rerun_agents: options.rerun_agents.clone(),
        rerun_override: wf_core::ModelDefaults {
            model: options.model_override.clone(),
            effort: options.effort_override.clone(),
        },
        from_phase: options.from_phase.clone(),
        budget_mode: options.budget_mode.map(Into::into),
        invalidate_on_git_change: options.invalidate_on_git_change,
        ..crate::mcp::RunWorkflowRequest::default()
    };
    launch_workflow_cli(root, request)
}

fn print_checkpoint_request(
    root: &std::path::Path,
    request: &serde_json::Value,
) -> Result<(), String> {
    let value = commands::checkpoint::dispatch(root, request, commands::checkpoint::CLI_OWNER)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn checkpoint_list_cli(root: &std::path::Path, run_id: &str) -> Result<(), String> {
    print_checkpoint_request(root, &serde_json::json!({"op":"list","runId":run_id}))
}

fn rewind_cli(root: &std::path::Path, options: &RewindOptions) -> Result<(), String> {
    let checkpoint = match (&options.checkpoint, &options.checkpoint_flag) {
        (Some(value), None) | (None, Some(value)) => value.as_str(),
        _ => return Err("rewind requires exactly one checkpoint identifier".into()),
    };
    if options.preview {
        if options.preview_hash.is_some() {
            return Err("--preview-hash is only accepted with --apply".into());
        }
        print_checkpoint_request(
            root,
            &serde_json::json!({
                "op":"preview",
                "runId":options.run_id,
                "checkpointId":checkpoint,
            }),
        )
    } else if options.apply {
        let hash = options
            .preview_hash
            .as_deref()
            .ok_or("--apply requires --preview-hash")?;
        print_checkpoint_request(
            root,
            &serde_json::json!({
                "op":"restore",
                "runId":options.run_id,
                "checkpointId":checkpoint,
                "previewHash":hash,
            }),
        )
    } else {
        Err("rewind requires --preview or --apply".into())
    }
}

fn fork_run_cli(root: &std::path::Path, run_id: &str) -> Result<(), String> {
    print_checkpoint_request(root, &serde_json::json!({"op":"fork","runId":run_id}))
}

fn compare_runs_cli(
    root: &std::path::Path,
    run_id: &str,
    other_run_id: &str,
) -> Result<(), String> {
    print_checkpoint_request(
        root,
        &serde_json::json!({
            "op":"compare",
            "runId":run_id,
            "otherRunId":other_run_id,
        }),
    )
}

fn channels_cli(
    root: &Path,
    project: Option<&Path>,
    command: &ChannelsCommand,
) -> Result<(), String> {
    let value = commands::channels::execute_current(root, project, command)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?
    );
    Ok(())
}

fn efficiency_cli(root: &Path, command: &EfficiencyCommand) -> Result<(), String> {
    let value = match command {
        EfficiencyCommand::Inspect { run_id } => {
            let dir = commands::select_run(root, run_id.as_deref())?;
            let report = commands::efficiency::inspect_run(&dir)?;
            serde_json::to_value(report)
        }
        EfficiencyCommand::Experiment { input } => {
            let report = commands::efficiency::evaluate_experiment_file(input)?;
            serde_json::to_value(report)
        }
        EfficiencyCommand::History { command } => match command {
            EfficiencyHistoryCommand::Record { input, opt_in } => {
                let report = commands::efficiency::evaluate_experiment_file(input)?;
                let entry = commands::efficiency::record_history(root, &report, *opt_in)?;
                serde_json::to_value(entry)
            }
            EfficiencyHistoryCommand::List => {
                let report = commands::efficiency::list_history(root)?;
                serde_json::to_value(report)
            }
            EfficiencyHistoryCommand::Recommend { role } => {
                let report = commands::efficiency::recommend_history(root, role.as_deref())?;
                serde_json::to_value(report)
            }
            EfficiencyHistoryCommand::Delete => {
                let report = commands::efficiency::delete_history(root)?;
                serde_json::to_value(report)
            }
        },
    }
    .map_err(|error| error.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?
    );
    Ok(())
}

fn launch_workflow_cli(
    root: &std::path::Path,
    request: crate::mcp::RunWorkflowRequest,
) -> Result<(), String> {
    let prepared = crate::mcp::inspect(root, request, None)?;
    commands::show_preview(&prepared.preview)?;
    let id = prepared.launch(commands::launch_runner)?;
    println!("{id}");
    Ok(())
}

struct RunOptions {
    script: Option<PathBuf>,
    name: Option<String>,
    args: String,
    cwd: Option<PathBuf>,
    budget: Option<u64>,
    budget_mode: Option<CliBudgetMode>,
    max_concurrent: Option<u64>,
}

fn run_cli(root: &std::path::Path, options: RunOptions) -> Result<(), String> {
    let RunOptions {
        script,
        name,
        args,
        cwd,
        budget,
        budget_mode,
        max_concurrent,
    } = options;
    if script.is_none() && name.is_none() {
        return Err("provide a script or --name".into());
    }
    // Relative CLI script paths are relative to the caller, even with --cwd.
    let script_path = script
        .as_deref()
        .map(crate::mcp::canonical_source_path)
        .transpose()?;
    let request = crate::mcp::RunWorkflowRequest {
        script: None,
        script_path,
        name,
        args: Some(
            serde_json::from_str(&args).map_err(|error| format!("invalid --args JSON: {error}"))?,
        ),
        cwd,
        budget,
        budget_mode: budget_mode.map(Into::into),
        max_concurrent: max_concurrent
            .map(usize::try_from)
            .transpose()
            .map_err(|error| error.to_string())?,
        resume_from: None,
        ..crate::mcp::RunWorkflowRequest::default()
    };
    launch_workflow_cli(root, request)
}

async fn watch_cli(root: PathBuf, run_id: Option<String>, project: bool) -> Result<(), String> {
    if project {
        commands::watch::run_project(&root).await
    } else {
        commands::watch::run(&root, run_id.as_deref()).await
    }
}

fn shell_cli(
    root: &Path,
    python: Option<PathBuf>,
    resume: Option<uuid::Uuid>,
) -> Result<(), String> {
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err("shell requires an interactive terminal".into());
    }
    if python.as_ref().is_some_and(|p| !p.is_absolute()) {
        return Err("--python requires an absolute path".into());
    }
    let python = python.unwrap_or_else(|| {
        if cfg!(windows) {
            root.join("shell-env/Scripts/python.exe")
        } else {
            PathBuf::from("python3")
        }
    });
    let backend = wf_codex::CodexBackend {
        program: wf_codex::resolve_codex(&wf_codex::Env::current())?,
        cwd: std::env::current_dir().map_err(|e| e.to_string())?,
        run_dir: root.into(),
    };
    backend.shell(
        &python,
        &std::env::current_exe().map_err(|e| e.to_string())?,
        resume.map(|id| id.to_string()).as_deref(),
    )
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
        let dir = commands::select_run(root, id)?;
        let state = runner::status(&dir)?;
        let summary = wf_store::summary::build(&dir, &state.status)?;
        let mut value = serde_json::to_value(state).map_err(|e| e.to_string())?;
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "summary".into(),
                serde_json::to_value(summary).map_err(|e| e.to_string())?,
            );
            object.insert(
                "cursor".into(),
                serde_json::Value::String(wf_store::summary::current_cursor(&dir)?),
            );
            object.insert(
                "team".into(),
                crate::commands::team::latest_board(&dir)?.unwrap_or(serde_json::Value::Null),
            );
        }
        value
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
async fn install_cli(
    root: std::path::PathBuf,
    plugin: Option<std::path::PathBuf>,
) -> Result<(), String> {
    let paths = commands::InstallPaths::current(root.clone())?;
    let backend = wf_codex::CodexBackend {
        program: wf_codex::resolve_codex(&wf_codex::Env::current())?,
        cwd: std::env::current_dir().map_err(|e| e.to_string())?,
        run_dir: root,
    };
    let report = if let Some(plugin) = plugin {
        let plugin = if plugin.is_absolute() {
            plugin
        } else {
            std::env::current_dir()
                .map_err(|e| e.to_string())?
                .join(plugin)
        };
        commands::install_plugin(&paths, &plugin, &backend).await?
    } else {
        commands::install(&paths, &backend).await?
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
    );
    Ok(())
}
