use crate::runner::{PreparedReferences, RunConfig, RunnerState, write_json};
use std::fmt::Write as _;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use wf_core::SourceIdentity;
use wf_engine::parse_script_with_hint;
use wf_store::RunDir;

/// # Errors
/// Rejects invalid JavaScript or metadata before creating a runnable record.
pub fn prepare_run(root: &Path, source: &str, config: &RunConfig) -> Result<RunDir, String> {
    let typescript = config.typescript
        || config
            .source_path
            .as_deref()
            .and_then(Path::extension)
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ts"));
    let mut script = parse_script_with_hint(source, typescript).map_err(|e| e.to_string())?;
    crate::workflow_policy::apply_invocation_policy(&mut script.meta, &config.args)?;
    if !config.cwd.is_absolute() || !config.cwd.is_dir() {
        return Err("cwd must be an existing absolute directory".into());
    }
    if config
        .max_concurrent
        .is_some_and(|n| !(1..=16).contains(&n))
    {
        return Err("concurrency must be between 1 and 16".into());
    }
    let mut config = config.clone();
    config.typescript = script.is_typescript();
    config.resolve_settings(root)?;
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis();
    let id = format!("run-{millis}-{}", uuid::Uuid::new_v4().simple());
    let dir = RunDir::create(root, &id).map_err(|e| e.to_string())?;
    fs::write(dir.script_path(), source).map_err(|e| e.to_string())?;
    write_json(&dir.path().join("meta.json"), &script.meta)?;
    write_json(&dir.path().join("args.json"), &config.args)?;
    write_json(&dir.path().join("run.json"), &config)?;
    RunnerState {
        status: "prepared".into(),
        pid: None,
        paused: false,
        endpoint: None,
        updated_at: None,
    }
    .save(&dir)?;
    Ok(dir)
}

/// # Errors
/// Reports an invalid run directory name.
pub fn run_id(dir: &RunDir) -> Result<String, String> {
    dir.path()
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::to_owned)
        .ok_or_else(|| "invalid run directory".into())
}

/// # Errors
/// Reports saved metadata/configuration errors.
pub fn preview(dir: &RunDir, resume: bool) -> Result<String, String> {
    preview_inner(dir, resume, resume.then_some(dir)).map(|(preview, _)| preview)
}
/// # Errors
/// Reports candidate input errors; existing role snapshots are only read.
pub fn preview_with_type_snapshots(
    dir: &RunDir,
    original: Option<&RunDir>,
) -> Result<String, String> {
    preview_with_references(dir, original).map(|(preview, _)| preview)
}

pub(crate) fn preview_with_references(
    dir: &RunDir,
    original: Option<&RunDir>,
) -> Result<(String, PreparedReferences), String> {
    preview_inner(dir, false, original)
}
fn preview_inner(
    dir: &RunDir,
    resume: bool,
    original: Option<&RunDir>,
) -> Result<(String, PreparedReferences), String> {
    let mut meta: wf_engine::WorkflowMeta =
        crate::runner::read_json(&dir.path().join("meta.json"))?;
    let cfg = RunConfig::load(dir)?;
    crate::workflow_policy::apply_invocation_policy(&mut meta, &cfg.args)?;
    let root = dir
        .path()
        .parent()
        .and_then(Path::parent)
        .ok_or("state root missing")?;
    let source = fs::read_to_string(dir.script_path()).map_err(|error| error.to_string())?;
    let (mut text, identities) = preview_data(root, &meta, &cfg, &source, original)?;
    if resume {
        let entries = wf_store::read_journal(dir.journal_path()).map_err(|e| e.to_string())?;
        let policy = wf_engine::ReusePolicy::from_journal_and_events(
            &entries,
            &wf_store::read_events(dir).map_err(|e| e.to_string())?,
        )?;
        writeln!(
            text,
            "Resume {}: at most {} cached agents",
            run_id(dir)?,
            policy.cached_count()
        )
        .map_err(|e| e.to_string())?;
        if let Some(warning) = super::resume_warning(dir)? {
            writeln!(text, "WARNING: {warning}").map_err(|e| e.to_string())?;
        }
    }
    Ok((text, identities))
}
pub(crate) fn preview_data(
    root: &Path,
    meta: &wf_engine::WorkflowMeta,
    cfg: &RunConfig,
    source: &str,
    original: Option<&RunDir>,
) -> Result<(String, PreparedReferences), String> {
    let mut effective = meta.clone();
    crate::workflow_policy::apply_invocation_policy(&mut effective, &cfg.args)?;
    let meta = &effective;
    let mut text = format!(
        "{}\n{}\nSandbox ceiling: {:?}\nScript: {}\nWorking directory: {}\nBudget (tokens): {}\nPhases: {}\n",
        meta.name,
        meta.description,
        meta.sandbox,
        cfg.source_path.as_ref().map_or_else(
            || "(inline script)".into(),
            |path| path.display().to_string()
        ),
        cfg.cwd.display(),
        cfg.budget
            .map_or_else(|| "unlimited".into(), |v| v.to_string()),
        meta.phases
            .iter()
            .map(|p| p.title.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    writeln!(text, "Args (JSON): {}", cfg.args).map_err(|e| e.to_string())?;
    if let Some(schema) = &meta.args_schema {
        let summary = schema.to_string();
        let end = summary.floor_char_boundary(summary.len().min(2048));
        let suffix = if end < summary.len() {
            " [truncated]"
        } else {
            ""
        };
        writeln!(text, "Args schema: {}{suffix}", &summary[..end]).map_err(|e| e.to_string())?;
        writeln!(
            text,
            "Args example: {}",
            wf_store::discovery::args_example(schema)
        )
        .map_err(|e| e.to_string())?;
    }
    if meta.cache_by_repo_state || cfg.invalidate_on_git_change {
        text.push_str("Read-only agent cache keys include the current Git state.\n");
    }
    let origin = cfg
        .source_origin
        .as_deref()
        .unwrap_or("explicit file or script");
    writeln!(text, "Origin: {origin}").map_err(|e| e.to_string())?;
    let filename = cfg.source_path.as_ref().and_then(|path| path.file_stem());
    let overridden = crate::embedded::BUILTIN_WORKFLOWS.iter().find(|(name, _)| {
        filename.is_some_and(|stem| stem.eq_ignore_ascii_case(name))
            || meta.name.eq_ignore_ascii_case(name)
    });
    if let Some((name, _)) = overridden
        && !is_builtin_origin(origin)
    {
        writeln!(
            text,
            "WARNING: overrides the builtin {name} workflow; origin {origin}; sandbox {:?}",
            meta.sandbox
        )
        .map_err(|e| e.to_string())?;
    }
    let (references, identities) = reference_preview(root, source, cfg, original)?;
    text.push_str(&references);
    if cfg.budget.is_some() {
        writeln!(text, "Budget mode: {}", cfg.budget_mode().as_str()).map_err(|e| e.to_string())?;
        text.push_str("Budget stops new agents at known token usage; active agents may overshoot. Missing usage prevents exact enforcement.\n");
    }
    Ok((text, identities))
}
fn is_builtin_origin(origin: &str) -> bool {
    // "incluido" is the legacy origin stored in existing run metadata.
    origin == "builtin" || origin == "incluido"
}
fn reference_preview(
    root: &Path,
    source: &str,
    cfg: &RunConfig,
    original: Option<&RunDir>,
) -> Result<(String, PreparedReferences), String> {
    use wf_core::AgentTypeRegistry;
    let refs = wf_engine::scan_refs(source);
    let mut registry =
        wf_store::AgentTypes::new(root.into(), cfg.cwd.clone(), crate::embedded::AGENT_TYPES);
    let mut text = String::new();
    if let Some(original) = original {
        registry = registry.preview_snapshots(original.path().into());
        text.push_str("Resume: previously used agent types keep their saved run snapshots.\n");
    }
    let mut identities = PreparedReferences::default();
    text.push_str(&child_preview(root, cfg, &refs, original, &mut identities)?);
    for name in refs.agent_types {
        let identity = match registry.resolve(&name) {
            Ok(def) => {
                writeln!(
                    text,
                    "Agent types: {} ({}) SHA-256: {}",
                    def.name, def.source, def.digest
                )
                .map_err(|e| e.to_string())?;
                if !is_builtin_origin(&def.source)
                    && crate::embedded::AGENT_TYPES
                        .iter()
                        .any(|(builtin, _)| builtin.eq_ignore_ascii_case(&name))
                {
                    writeln!(text,"WARNING: {} overrides the builtin type; actual origin: {}; type sandbox: {:?}",def.name,def.source,def.sandbox).map_err(|e|e.to_string())?;
                }
                SourceIdentity::Resolved {
                    origin: def.source,
                    digest: def.digest,
                }
            }
            Err(error) => {
                writeln!(text, "WARNING: agent type {name}: {error}").map_err(|e| e.to_string())?;
                SourceIdentity::Unavailable
            }
        };
        identities.agent_types.insert(name.to_lowercase(), identity);
    }
    if refs.dynamic {
        text.push_str("WARNING: dynamic references are resolved at runtime, always within the sandbox ceiling.\n");
    }
    Ok((text, identities))
}
struct ResolvedStoredWorkflows {
    inner: wf_engine::StoredWorkflows,
    root: PathBuf,
    cwd: PathBuf,
}

impl wf_engine::WorkflowSource for ResolvedStoredWorkflows {
    fn load(&self, reference: &wf_engine::WorkflowRef) -> Result<wf_engine::LoadedChild, String> {
        if let wf_engine::WorkflowRef::Name(name) = reference {
            if name.contains(':') || name.contains('/') {
                return wf_store::discovery::resolve(&self.root, &self.cwd, name)?.map_or_else(
                    || Err(format!("saved child workflow not found: {name}")),
                    resolved_child,
                );
            }
            return match self.inner.load(reference) {
                Ok(loaded) => Ok(loaded),
                Err(error) if error.contains("not found") => {
                    match wf_store::discovery::resolve(&self.root, &self.cwd, name)? {
                        Some(resolved) => resolved_child(resolved),
                        None => Err(error),
                    }
                }
                Err(error) => Err(error),
            };
        }
        self.inner.load(reference)
    }
}

fn resolved_child(
    resolved: wf_store::discovery::ResolvedWorkflow,
) -> Result<wf_engine::LoadedChild, String> {
    let typescript = resolved
        .source_path
        .as_deref()
        .and_then(Path::extension)
        .is_some_and(|extension| extension.eq_ignore_ascii_case("ts"));
    let parsed = wf_engine::parse_script_with_hint(&resolved.source, typescript)
        .map_err(|error| error.to_string())?;
    let digest = crate::commands::digest(resolved.source.as_bytes());
    Ok(wf_engine::LoadedChild {
        parsed,
        digest,
        source: resolved.origin,
    })
}

fn child_preview(
    root: &Path,
    cfg: &RunConfig,
    refs: &wf_engine::ScriptRefs,
    original: Option<&RunDir>,
    identities: &mut PreparedReferences,
) -> Result<String, String> {
    use wf_engine::{WorkflowRef, WorkflowSource};
    let mut stored = wf_engine::StoredWorkflows::new(root.into(), cfg.cwd.clone());
    if let Some(original) = original {
        stored = stored.preview_snapshots(original.path().into());
    }
    let source = ResolvedStoredWorkflows {
        inner: stored,
        root: root.into(),
        cwd: cfg.cwd.clone(),
    };
    let mut text = String::new();
    if !refs.workflows.is_empty() || !refs.workflow_paths.is_empty() || refs.dynamic {
        text.push_str("This script may launch child workflows within the approved sandbox ceiling. Resume uses their saved snapshots.\n");
    }
    let references = refs
        .workflows
        .iter()
        .cloned()
        .map(WorkflowRef::Name)
        .chain(refs.workflow_paths.iter().cloned().map(WorkflowRef::Path));
    for reference in references {
        let identity = match source.load(&reference) {
            Ok(child) => {
                writeln!(
                    text,
                    "Children: {} ({}; sandbox {:?}) SHA-256: {}",
                    child.parsed.meta.name, child.source, child.parsed.meta.sandbox, child.digest
                )
                .map_err(|e| e.to_string())?;
                SourceIdentity::Resolved {
                    origin: child.source,
                    digest: child.digest,
                }
            }
            Err(error) => {
                writeln!(text, "WARNING: child {reference:?}: {error}")
                    .map_err(|e| e.to_string())?;
                SourceIdentity::Unavailable
            }
        };
        identities.workflows.push((reference, identity));
    }
    Ok(text)
}
/// # Errors
/// Reports a diagnostic output failure; never reads stdin or asks for confirmation.
pub fn show_preview(preview: &str) -> Result<(), String> {
    writeln!(io::stderr(), "{preview}").map_err(|error| error.to_string())
}

/// # Errors
/// Reports detachment/startup failure and the path to the runner's diagnostic log.
pub fn launch_runner(dir: &RunDir) -> Result<u32, String> {
    launch_with_program(dir, &std::env::current_exe().map_err(|e| e.to_string())?)
}

/// Separate executable argument permits integration tests without a production fake backend.
/// # Errors
/// Reports startup or detachment errors.
pub fn launch_with_program(dir: &RunDir, program: &Path) -> Result<u32, String> {
    let root: PathBuf = dir
        .path()
        .parent()
        .and_then(Path::parent)
        .ok_or("invalid run directory")?
        .into();
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.path().join("runner.log"))
        .map_err(|e| e.to_string())?;
    let mut command = Command::new(program);
    command
        .arg("runner")
        .arg(run_id(dir)?)
        .env("CODEX_WF_HOME", root)
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    let mut command = process_wrap::std::CommandWrap::from(command);
    #[cfg(windows)]
    command.wrap(process_wrap::std::CreationFlags(
        windows::Win32::System::Threading::CREATE_BREAKAWAY_FROM_JOB
            | windows::Win32::System::Threading::DETACHED_PROCESS
            | windows::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP,
    ));
    #[cfg(unix)]
    command.wrap(process_wrap::std::ProcessSession);
    let startup = crate::runner::startup_path(dir);
    write_json(&startup, &SystemTime::now())?;
    let spawned = command.spawn();
    #[cfg(windows)]
    let spawned = match spawned {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            let warning = "Windows denied breakaway from the inherited process job. Runner starts in the background but can be interrupted when the host closes; use resume afterwards.";
            write_json(&dir.path().join("detachment-warning.json"), &warning)?;
            eprintln!("WARNING: {warning}");
            // A repeated wrapper registration merges instead of replacing flags.
            command = process_wrap::std::CommandWrap::from(command.into_command());
            command.wrap(process_wrap::std::CreationFlags(
                windows::Win32::System::Threading::DETACHED_PROCESS
                    | windows::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP,
            ));
            command.spawn()
        }
        other => other,
    };
    let mut child = spawned.map_err(|e| {
        let _ = fs::remove_file(&startup);
        format!(
            "cannot start background runner: {e}; log: {}",
            dir.path().join("runner.log").display()
        )
    })?;
    let pid = child.id();
    let started = Instant::now();
    loop {
        if let Some(exit) = child.try_wait().map_err(|e| e.to_string())? {
            if !exit.success() {
                let _ = fs::remove_file(&startup);
                return Err(format!(
                    "runner exited {exit}; see {}",
                    dir.path().join("runner.log").display()
                ));
            }
            break;
        }
        if crate::runner::status(dir)?.status != "prepared" {
            let _ = fs::remove_file(&startup);
            break;
        }
        if started.elapsed() > Duration::from_secs(5) {
            write_json(&startup, &serde_json::json!({"pid": pid}))?;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    #[cfg(unix)]
    reap_background(child)?;
    Ok(pid)
}

#[cfg(unix)]
pub(super) fn reap_background(
    mut child: Box<dyn process_wrap::std::ChildWrapper>,
) -> Result<(), String> {
    std::thread::Builder::new()
        .name("codex-wf-reaper".into())
        .spawn(move || {
            let _ = child.wait();
        })
        .map(|_| ())
        .map_err(|error| format!("cannot start child reaper: {error}"))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn detached_runner_does_not_leave_zombie_in_parent() -> Result<(), String> {
        let mut command = std::process::Command::new("sleep");
        command.arg("0.1");
        let mut command = process_wrap::std::CommandWrap::from(command);
        command.wrap(process_wrap::std::ProcessSession);
        let child = command.spawn().map_err(|error| error.to_string())?;
        let entry = std::path::PathBuf::from(format!("/proc/{}", child.id()));
        super::reap_background(child)?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while entry.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!entry.exists());
        Ok(())
    }
}
