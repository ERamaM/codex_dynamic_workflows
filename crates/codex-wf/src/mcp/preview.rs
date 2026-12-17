use crate::{
    commands,
    runner::{RunConfig, WorkflowOwner},
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use std::{fmt::Write as _, path::Path, path::PathBuf};

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)] // The public MCP request exposes independent boolean switches.
pub struct RunWorkflowRequest {
    pub script: Option<String>,
    pub script_path: Option<PathBuf>,
    pub name: Option<String>,
    /// Actual JSON value, not a string containing encoded JSON. Check Args (JSON) in preview.
    #[schemars(schema_with = "json_args_schema")]
    pub args: Option<Value>,
    pub cwd: Option<PathBuf>,
    pub budget: Option<u64>,
    #[schemars(schema_with = "budget_mode_schema")]
    pub budget_mode: Option<wf_core::config::BudgetMode>,
    pub resume_from: Option<String>,
    #[serde(default)]
    pub force: bool,
    /// Re-evaluate repo.* reads when resuming.
    #[serde(default)]
    pub invalidate_repo: bool,
    #[serde(default)]
    pub rerun_agents: Vec<String>,
    #[serde(skip)]
    #[schemars(skip)]
    pub rerun_override: wf_core::ModelDefaults,
    pub from_phase: Option<String>,
    #[serde(default)]
    pub invalidate_on_git_change: bool,
    pub max_concurrent: Option<usize>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    #[schemars(range(min = 0, max = 50))]
    pub wait_seconds: u64,
}
fn budget_mode_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"enum": ["effective", "gross", null]})
}

fn json_args_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    // An unconstrained `true` schema gives native clients no argument type to
    // preserve. Declare all JSON types to make arrays/objects explicit.
    schemars::json_schema!({
        "type":["array","boolean","null","number","object","string"],
        "items":{},"additionalProperties":true,
        "description":"Actual JSON arguments, not encoded JSON text. Preserve arrays and objects as JSON values."
    })
}
#[derive(Debug)]
pub struct ValidatedWorkflow {
    root: PathBuf,
    resume_fingerprint: Option<String>,
    pub(super) source: String,
    pub(super) config: RunConfig,
    pub(super) resume: Option<wf_store::RunDir>,
    pub preview: String,
    pub(super) meta: wf_engine::WorkflowMeta,
}

/// Inspect a locally requested workflow without writing files or running its script.
/// # Errors
/// Reports invalid source, arguments, references, settings and resume state.
pub fn inspect_workflow(
    root: &Path,
    request: RunWorkflowRequest,
) -> Result<ValidatedWorkflow, String> {
    inspect(root, request, None)
}
pub(crate) fn inspect(
    root: &Path,
    mut request: RunWorkflowRequest,
    owner: Option<WorkflowOwner>,
) -> Result<ValidatedWorkflow, String> {
    let resume = resolve_resume(root, &request, owner.as_ref())?;
    let resume_fingerprint = resume
        .as_ref()
        .map(|dir| {
            commands::validate_resume(dir, request.force)?;
            super::commit::resume_fingerprint(dir)
        })
        .transpose()?;
    let previous = resume.as_ref().map(RunConfig::load).transpose()?;
    let selectors = usize::from(request.script.is_some())
        + usize::from(request.script_path.is_some())
        + usize::from(request.name.is_some());
    if selectors > 1 || (selectors == 0 && resume.is_none()) {
        return Err("provide exactly one of script, script_path or name (or resume_from)".into());
    }
    let cwd = request
        .cwd
        .take()
        .or_else(|| previous.as_ref().map(|c| c.cwd.clone()))
        .map_or_else(std::env::current_dir, Ok)
        .map_err(|e| e.to_string())?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let SelectedSource {
        source,
        source_path,
        origin,
        warning,
    } = select_source(&mut request, root, &cwd, resume.as_ref(), previous.as_ref())?;
    // Parsing precedes state creation, including sandbox ceiling validation.
    let mut script = parse_selected(
        &source,
        source_path.as_deref(),
        selectors == 0,
        previous.as_ref(),
    )?;
    let mut config = RunConfig::new(
        cwd,
        request
            .args
            .take()
            .or_else(|| previous.as_ref().map(|c| c.args.clone()))
            .unwrap_or(Value::Null),
        request
            .budget
            .or_else(|| previous.as_ref().and_then(|c| c.budget)),
    );
    apply_resume_options(&mut config, &mut request, previous.as_ref());
    config.settings = previous.as_ref().and_then(|config| config.settings.clone());
    config.max_concurrent = request
        .max_concurrent
        .or_else(|| previous.as_ref().and_then(|config| config.max_concurrent));
    config.source_path = source_path;
    config.source_origin = origin;
    config.typescript = script.is_typescript();
    if let Some(WorkflowOwner::Hosted(session)) = &owner {
        config.notification_session = Some(session.clone());
    }
    config.owner = owner.or_else(|| {
        let previous = previous.as_ref()?;
        previous.owner.clone().or_else(|| {
            previous
                .notification_session
                .clone()
                .map(WorkflowOwner::Hosted)
        })
    });
    crate::workflow_policy::apply_invocation_policy(&mut script.meta, &config.args)?;
    config.resolve_settings(root)?;
    config.override_budget_mode(request.budget_mode);
    let (mut preview, references) =
        commands::preview_data(root, &script.meta, &config, &source, resume.as_ref())?;
    config.prepared_references = references;
    if let Some(warning) = warning {
        writeln!(preview, "WARNING: {warning}").map_err(|error| error.to_string())?;
    }
    describe_completion(&mut preview, &config)?;
    if let Some(original) = &resume {
        append_resume_preview(&mut preview, original, &config)?;
    }
    Ok(ValidatedWorkflow {
        root: root.into(),
        resume_fingerprint,
        source,
        config,
        resume,
        preview,
        meta: script.meta,
    })
}
fn describe_completion(preview: &mut String, config: &RunConfig) -> Result<(), String> {
    if let Some(session) = &config.notification_session {
        writeln!(
            preview,
            "Completion notification to hosted session {} / {} (run id/status only).",
            session.host_id, session.thread_id
        )
        .map_err(|e| e.to_string())?;
    } else {
        preview.push_str("Completion return: workflow_wait in the calling turn; no automatic idle-session push channel.\n");
    }
    Ok(())
}

fn parse_selected(
    source: &str,
    path: Option<&Path>,
    implicit_resume: bool,
    previous: Option<&RunConfig>,
) -> Result<wf_engine::ParsedScript, String> {
    let typescript = path
        .and_then(Path::extension)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ts"))
        || (implicit_resume && previous.is_some_and(|run| run.typescript));
    wf_engine::parse_script_with_hint(source, typescript).map_err(|error| error.to_string())
}

impl ValidatedWorkflow {
    pub(crate) fn source_digest(&self) -> String {
        commands::digest(self.source.as_bytes())
    }
    /// # Errors
    /// Rejects changed static references, changed resume state, or startup failures.
    pub fn launch(
        self,
        launch: impl FnOnce(&wf_store::RunDir) -> Result<u32, String>,
    ) -> Result<String, String> {
        let candidate = commands::prepare_run(&self.root, &self.source, &self.config)?;
        super::commit::launch_candidate(
            &candidate,
            self.resume.as_ref(),
            self.resume_fingerprint.as_deref(),
            launch,
        )
    }
    #[must_use]
    pub fn dry_run(self) -> Value {
        let warnings: Vec<_> = self
            .preview
            .lines()
            .filter_map(|line| line.strip_prefix("WARNING: "))
            .collect();
        serde_json::json!({
            "dryRun": true,
            "preview": self.preview,
            "meta": self.meta,
            "references": self.config.prepared_references,
            "warnings": warnings,
            "surfaces": crate::surface::SURFACES
        })
    }
}

pub(crate) fn client_capabilities(meta: &rmcp::model::RequestMetaObject) -> Value {
    let value = serde_json::to_value(meta).unwrap_or(Value::Null);
    value
        .get("clientCapabilities")
        .or_else(|| value.get("client_capabilities"))
        .cloned()
        .unwrap_or(Value::Null)
}

/// Surface adapter shared by MCP launch/open paths and the integrated view.
pub(crate) fn panel_outcome(
    root: &Path,
    id: &str,
    cwd: &Path,
    panel: &wf_core::config::PanelConfig,
    explicit: bool,
    client_capabilities: &Value,
    summary_text: &str,
) -> Result<Value, String> {
    let decision = crate::surface::decide(panel, client_capabilities, explicit, id);
    let legacy = panel.surface.is_none();
    let mut outcome = if legacy || decision.external {
        let terminal_panel = crate::terminal::open_configured(root, id, cwd, panel, explicit);
        serde_json::to_value(terminal_panel).map_err(|error| error.to_string())?
    } else {
        let command = if decision.manual {
            crate::terminal::manual_panel_command(
                root,
                id,
                if decision.selected == "browser" {
                    "ui"
                } else {
                    "watch"
                },
            )
        } else {
            decision.command.clone()
        };
        serde_json::json!({
            "opened": false,
            "command": command,
            "warning": decision.warning,
        })
    };
    let text_fallback = if summary_text.is_empty() {
        "Workflow status and controls are available through workflow_status and workflow_control (pause, continue, stop, detail).".to_owned()
    } else {
        format!(
            "{summary_text}\nActions: workflow_control (pause, continue, stop); workflow_status (detail)."
        )
    };
    if let Some(object) = outcome.as_object_mut() {
        object.insert("mode".into(), Value::String(decision.selected.clone()));
        object.insert("surface".into(), Value::String(decision.configured.clone()));
        object.insert("renderer".into(), Value::Bool(decision.renderer));
        object.insert("manual".into(), Value::Bool(decision.manual));
        object.insert("fallback".into(), Value::String(decision.fallback.clone()));
        object.insert("textFallback".into(), Value::String(text_fallback));
        object.insert("actions".into(), Value::Array(crate::surface::actions()));
        if decision.selected == "browser" {
            object.insert(
                "localAccess".into(),
                Value::String("manual-token-only".into()),
            );
        }
        if !summary_text.is_empty() {
            object.insert("summary".into(), Value::String(summary_text.to_owned()));
        }
        if decision.selected == "inline"
            && decision.renderer
            && let Ok(card) = crate::integration::ui::card_resource(
                &format!("Workflow {id}"),
                "running",
                summary_text,
            )
        {
            object.insert(
                "resource".into(),
                serde_json::json!({
                    "uri": card.uri,
                    "mimeType": card.mime_type,
                    "textFallback": card.text_fallback
                }),
            );
            object.insert(
                "card".into(),
                serde_json::to_value(card).map_err(|error| error.to_string())?,
            );
        }
    }
    Ok(outcome)
}
fn apply_resume_options(
    config: &mut RunConfig,
    request: &mut RunWorkflowRequest,
    previous: Option<&RunConfig>,
) {
    config.invalidate_repo = request.invalidate_repo;
    config.rerun_agents = std::mem::take(&mut request.rerun_agents);
    config.rerun_override = std::mem::take(&mut request.rerun_override);
    config.from_phase = request.from_phase.take();
    config.invalidate_on_git_change = request.invalidate_on_git_change
        || previous.is_some_and(|config| config.invalidate_on_git_change);
}

fn resolve_resume(
    root: &std::path::Path,
    request: &RunWorkflowRequest,
    owner: Option<&WorkflowOwner>,
) -> Result<Option<wf_store::RunDir>, String> {
    request.rerun_override.validate()?;
    if !request.rerun_override.is_empty() && request.rerun_agents.len() != 1 {
        return Err("model or effort override requires exactly one --rerun agent ID".into());
    }
    let Some(id) = request.resume_from.as_deref() else {
        return if request.invalidate_repo
            || !request.rerun_agents.is_empty()
            || request.from_phase.is_some()
        {
            Err("repository refresh, rerun_agents and from_phase require resume_from".into())
        } else {
            Ok(None)
        };
    };
    let dir = commands::select_run(root, Some(id))?;
    if let Some(caller) = owner
        && !RunConfig::load(&dir)?.is_owned_by(caller)
    {
        return Err("workflow is not owned by this MCP caller".into());
    }
    Ok(Some(dir))
}

#[derive(Debug)]
struct SelectedSource {
    source: String,
    source_path: Option<PathBuf>,
    origin: Option<String>,
    warning: Option<String>,
}
fn select_source(
    request: &mut RunWorkflowRequest,
    root: &std::path::Path,
    cwd: &std::path::Path,
    resume: Option<&wf_store::RunDir>,
    previous: Option<&RunConfig>,
) -> Result<SelectedSource, String> {
    let saved = request
        .name
        .take()
        .map(|name| {
            wf_store::Workflows::new(root.into())
                .find(cwd)
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|w| w.name.to_lowercase() == name.to_lowercase())
                .ok_or_else(|| format!("saved workflow not found: {name}"))
        })
        .transpose()?;
    let source_path = request
        .script_path
        .take()
        .or_else(|| {
            saved
                .as_ref()
                .and_then(|workflow| workflow.source.file_path().map(PathBuf::from))
        })
        .map(|p| if p.is_absolute() { p } else { cwd.join(p) })
        .map(|p| canonical_source_path(&p))
        .transpose()?;
    let source = if let Some(script) = request.script.take() {
        script
    } else if let Some(path) = &source_path {
        read_source(path)?
    } else if let Some(saved) = &saved {
        saved.source.read_text().map_err(|e| e.to_string())?
    } else if let Some(dir) = &resume {
        return resume_source(dir, previous);
    } else {
        return Err("script is required".into());
    };
    let origin = saved.as_ref().map(wf_store::SavedWorkflow::origin);
    Ok(SelectedSource {
        source,
        source_path,
        origin,
        warning: None,
    })
}

pub(crate) fn canonical_source_path(path: &Path) -> Result<PathBuf, String> {
    wf_store::refuse_links(path).map_err(|error| error.to_string())?;
    wf_store::canonicalize_display(path).map_err(|error| error.to_string())
}

fn read_source(path: &Path) -> Result<String, String> {
    wf_store::WorkflowSourceRef::File(path.to_owned())
        .read_text()
        .map_err(|error| error.to_string())
}

fn resume_source(
    dir: &wf_store::RunDir,
    previous: Option<&RunConfig>,
) -> Result<SelectedSource, String> {
    let source_path = previous.and_then(|run| run.source_path.clone());
    let origin = previous.and_then(|run| run.source_origin.clone());
    let mut warning = None;
    let mut path = dir.script_path();
    if let Some(original) = &source_path {
        wf_store::refuse_links(original).map_err(|error| error.to_string())?;
        if original.try_exists().map_err(|error| error.to_string())? {
            path = canonical_source_path(original)?;
        } else {
            warning = Some(format!(
                "Original workflow source {} is missing. Using the saved script.",
                original.display()
            ));
        }
    }
    Ok(SelectedSource {
        source: read_source(&path)?,
        source_path,
        origin,
        warning,
    })
}

fn append_resume_preview(
    preview: &mut String,
    original: &wf_store::RunDir,
    config: &RunConfig,
) -> Result<(), String> {
    if config.invalidate_repo {
        preview.push_str("Repository reads will be refreshed from the current worktree.\n");
    }
    let entries = wf_store::read_journal(original.journal_path()).map_err(|e| e.to_string())?;
    let reuse = wf_engine::ReusePolicy::from_journal_and_events(
        &entries,
        &wf_store::read_events(original).map_err(|e| e.to_string())?,
    )?
    .with_selection(&config.rerun_agents, config.from_phase.as_deref())?;
    writeln!(
        preview,
        "Resume {}: at most {} cached agents",
        commands::run_id(original)?,
        reuse.cached_count()
    )
    .map_err(|e| e.to_string())?;
    if !config.rerun_override.is_empty() {
        writeln!(
            preview,
            "Agent override: model {} · effort {}",
            config.rerun_override.model.as_deref().unwrap_or("inherit"),
            config.rerun_override.effort.as_deref().unwrap_or("inherit"),
        )
        .map_err(|error| error.to_string())?;
    }
    if let Some(warning) = commands::resume_warning(original)? {
        writeln!(preview, "WARNING: {warning}").map_err(|e| e.to_string())?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_falls_back_to_saved_script_when_source_deleted_and_clears_path_on_inline_override()
    -> Result<(), String> {
        let root = tempfile::tempdir().map_err(|error| error.to_string())?;
        let path = root.path().join("original.ts");
        let source =
            "export const meta={name:'saved',description:'test'}; return Array<number>(3).length;";
        let mut config = RunConfig::new(root.path().into(), Value::Null, None);
        config.source_path = Some(path.clone());
        std::fs::write(&path, source).map_err(|error| error.to_string())?;
        let dir = commands::prepare_run(root.path(), source, &config)?;
        wf_store::RunSink::acquire(&dir)
            .map_err(|error| error.to_string())?
            .record_revision(1, commands::digest(source.as_bytes()))?;
        std::fs::remove_file(&path).map_err(|error| error.to_string())?;
        let mut request = RunWorkflowRequest {
            resume_from: Some(commands::run_id(&dir)?),
            ..Default::default()
        };
        request.script =
            Some("export const meta={name:'inline',description:'test'}; return 2;".into());
        let inline = inspect(root.path(), request.clone(), None)?;
        assert_eq!(inline.config.source_path, None);
        assert!(!inline.config.typescript);
        request.script = None;
        let fallback = inspect(root.path(), request, None)?;
        assert_eq!(fallback.source, source);
        assert_eq!(fallback.config.source_path, Some(path));
        assert!(fallback.preview.contains("saved script"));
        assert!(fallback.config.typescript);
        Ok(())
    }

    #[test]
    fn unsuccessful_first_launch_removes_staged_candidate() -> Result<(), String> {
        let root = tempfile::tempdir().map_err(|error| error.to_string())?;
        let request = RunWorkflowRequest {
            cwd: Some(root.path().into()),
            script: Some("export const meta={name:'launch',description:'test'}; return 2;".into()),
            ..Default::default()
        };
        let error =
            inspect(root.path(), request, None)?.launch(|_| Err("fixture launch failed".into()));
        assert_eq!(error, Err("fixture launch failed".into()));
        assert_eq!(commands::list_runs(root.path())?.len(), 0);
        Ok(())
    }
}
