use super::tokens::StagedRun;
use super::{PendingStart, WorkflowService};
use crate::{
    commands,
    runner::{RunConfig, WorkflowOwner},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fmt::Write as _,
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrepareRequest {
    pub script: Option<String>,
    pub script_path: Option<PathBuf>,
    pub name: Option<String>,
    /// Actual JSON value, not a string containing encoded JSON. Check Args (JSON) in preview.
    #[schemars(schema_with = "json_args_schema")]
    pub args: Option<Value>,
    pub cwd: Option<PathBuf>,
    pub budget: Option<u64>,
    pub resume_from: Option<String>,
    #[serde(default)]
    pub force: bool,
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
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedWorkflow {
    pub token: String,
    pub run_id: String,
    pub preview: String,
    pub expires_in_seconds: u64,
}
impl WorkflowService {
    /// Validate without evaluating the workflow or launching processes.
    /// # Errors
    /// Reports invalid source, ambiguous selection, paths, resume state or pending limit.
    pub fn prepare(&mut self, request: PrepareRequest) -> Result<PreparedWorkflow, String> {
        self.prepare_in_session(request, None)
    }
    /// # Errors
    /// As prepare, additionally binding completion delivery and approval to the caller.
    pub fn prepare_in_session(
        &mut self,
        request: PrepareRequest,
        session: Option<wf_watch::SessionRef>,
    ) -> Result<PreparedWorkflow, String> {
        self.prepare_owned(request, session.map(WorkflowOwner::Hosted))
    }

    pub(super) fn prepare_owned(
        &mut self,
        mut request: PrepareRequest,
        owner: Option<WorkflowOwner>,
    ) -> Result<PreparedWorkflow, String> {
        let now = Instant::now();
        self.tokens
            .retain(|_, p| now.saturating_duration_since(p.issued_at()) < Duration::from_mins(15));
        if self.tokens.len() >= 256 {
            return Err("too many pending starts (256); finish or wait for expiration".into());
        }
        let resume = resolve_resume(&self.root, &request, owner.as_ref())?;
        let previous = resume.as_ref().map(RunConfig::load).transpose()?;
        let selectors = usize::from(request.script.is_some())
            + usize::from(request.script_path.is_some())
            + usize::from(request.name.is_some());
        if selectors > 1 || (selectors == 0 && resume.is_none()) {
            return Err(
                "provide exactly one of script, script_path or name (or resume_from)".into(),
            );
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
        } = select_source(
            &mut request,
            &self.root,
            &cwd,
            resume.as_ref(),
            previous.as_ref(),
            selectors,
        )?;
        // Parsing precedes state creation, including sandbox ceiling validation.
        wf_engine::parse_script(&source).map_err(|e| e.to_string())?;
        let mut config = RunConfig::new(
            cwd,
            request
                .args
                .or_else(|| previous.as_ref().map(|c| c.args.clone()))
                .unwrap_or(Value::Null),
            request
                .budget
                .or_else(|| previous.as_ref().and_then(|c| c.budget)),
        );
        config.settings = previous.as_ref().and_then(|config| config.settings.clone());
        config.max_concurrent = previous.as_ref().and_then(|config| config.max_concurrent);
        config.source_path = source_path.or_else(|| {
            previous
                .as_ref()
                .and_then(|config| config.source_path.clone())
        });
        config.source_origin = origin;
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
        let candidate = commands::prepare_run(&self.root, &source, &config)?;
        let staging = StagedRun(Some(candidate.clone()));
        let (mut preview, references) =
            commands::preview_with_references(&candidate, resume.as_ref())?;
        let mut config = RunConfig::load(&candidate)?;
        config.prepared_references = references;
        crate::runner::write_json(&candidate.path().join("run.json"), &config)?;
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
        if let Some(original) = &resume {
            append_resume_preview(&mut preview, original)?;
        }
        let run_id = commands::run_id(&candidate)?;
        let token = uuid::Uuid::new_v4().to_string();
        let pending = PendingStart::new(candidate, resume, preview.clone(), staging)?;
        self.tokens.insert(token.clone(), pending);
        Ok(PreparedWorkflow {
            token,
            run_id,
            preview,
            expires_in_seconds: 900,
        })
    }
}

fn resolve_resume(
    root: &std::path::Path,
    request: &PrepareRequest,
    owner: Option<&WorkflowOwner>,
) -> Result<Option<wf_store::RunDir>, String> {
    let Some(id) = request.resume_from.as_deref() else {
        return Ok(None);
    };
    let dir = commands::select_run(root, Some(id))?;
    if let Some(caller) = owner
        && !RunConfig::load(&dir)?.is_owned_by(caller)
    {
        return Err("workflow is not owned by this MCP caller".into());
    }
    commands::validate_resume(&dir, request.force)?;
    Ok(Some(dir))
}

#[derive(Debug)]
struct SelectedSource {
    source: String,
    source_path: Option<PathBuf>,
    origin: Option<String>,
}
fn select_source(
    request: &mut PrepareRequest,
    root: &std::path::Path,
    cwd: &std::path::Path,
    resume: Option<&wf_store::RunDir>,
    previous: Option<&RunConfig>,
    selectors: usize,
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
        .map(|p| wf_store::canonicalize_display(&p).map_err(|e| e.to_string()))
        .transpose()?;
    let source = if let Some(script) = request.script.take() {
        script
    } else if let Some(path) = &source_path {
        wf_store::WorkflowSourceRef::File(path.clone())
            .read_text()
            .map_err(|e| e.to_string())?
    } else if let Some(saved) = &saved {
        saved.source.read_text().map_err(|e| e.to_string())?
    } else if let Some(dir) = &resume {
        let path = previous
            .as_ref()
            .and_then(|c| c.source_path.clone())
            .unwrap_or_else(|| dir.script_path());
        std::fs::read_to_string(path).map_err(|e| e.to_string())?
    } else {
        return Err("script is required".into());
    };
    let origin = saved
        .as_ref()
        .map(wf_store::SavedWorkflow::origin)
        .or_else(|| {
            if selectors == 0 {
                previous
                    .as_ref()
                    .and_then(|previous| previous.source_origin.clone())
            } else {
                None
            }
        });
    Ok(SelectedSource {
        source,
        source_path,
        origin,
    })
}

fn append_resume_preview(preview: &mut String, original: &wf_store::RunDir) -> Result<(), String> {
    let entries = wf_store::read_journal(original.journal_path()).map_err(|e| e.to_string())?;
    let reuse = wf_engine::ReusePolicy::from_journal_and_events(
        &entries,
        &wf_store::read_events(original).map_err(|e| e.to_string())?,
    )?;
    writeln!(
        preview,
        "Resume {}: at most {} cached agents",
        commands::run_id(original)?,
        reuse.cached_count()
    )
    .map_err(|e| e.to_string())?;
    if let Some(warning) = commands::resume_warning(original)? {
        writeln!(preview, "WARNING: {warning}").map_err(|e| e.to_string())?;
    }

    Ok(())
}
