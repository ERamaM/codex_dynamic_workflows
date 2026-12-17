//! Read-only team board projection and explicit verified-task staging.
use crate::runner::RunConfig;
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use wf_core::{AgentOutcome, WorktreeInfo};
use wf_store::{JournalEntry, RunDir, RunLock};

const MAX_PATCH_BYTES: usize = 64 * 1024 * 1024;
const MAX_WORKTREE_ENTRIES: usize = 100_000;
const MAX_BOARD_TASKS: usize = 4096;
const MAX_PLAN_HISTORY_REVISIONS: usize = 4;
const MAX_PLAN_REASON_BYTES: usize = 512;
const MAX_PLAN_CHANGE_IDS: usize = 32;
const MAX_PLAN_ID_BYTES: usize = 128;
const TESTS_NOTE: &str = "No test commands are executed from agent data; validation is limited to structural Git checks before any future application.";

#[derive(Debug, Clone)]
struct StageTask {
    id: String,
    owner: String,
    normalized_paths: Vec<String>,
    depends_on: Vec<String>,
    priority: i64,
    agent_id: Option<String>,
}

#[derive(Debug)]
struct ParsedBoard {
    tasks: Vec<StageTask>,
    done_ids: BTreeSet<String>,
    members: BTreeSet<String>,
}

#[derive(Debug, Clone)]
struct WorktreeCandidate {
    tree: WorktreeInfo,
    agent_id: String,
}

struct TaskPlan {
    task: StageTask,
    tree: WorktreeInfo,
    patch: crate::repo::git::PreservedPatch,
    changed_paths: Vec<String>,
    base_oid: git2::Oid,
}

struct TaskOutcome {
    plan: Option<TaskPlan>,
    validation: Value,
    errors: Vec<String>,
}

enum StagingOutcome {
    Staged(PathBuf),
    Conflict(Value),
}

struct StageContext<'a> {
    run_id: &'a str,
    config: &'a RunConfig,
    members: &'a BTreeSet<String>,
    candidates: &'a [WorktreeCandidate],
    worktree_root: &'a Path,
}

/// Project the latest public team board for a run without reading a missing journal.
/// # Errors
/// Reports corrupt journal records or invalid team snapshot projections.
pub(crate) fn latest_board(dir: &RunDir) -> Result<Option<Value>, String> {
    let path = dir.journal_path();
    if !path.is_file() {
        return Ok(None);
    }
    let entries = wf_store::read_journal(path).map_err(|error| error.to_string())?;
    let board = wf_engine::team_status(&entries)?;
    Ok(board.map(sanitize_board))
}

fn sanitize_board(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut visible = Map::new();
            for (key, value) in map {
                if key == "planHistory" {
                    visible.insert(key, Value::Array(sanitize_plan_history(&value)));
                    continue;
                }
                if matches!(
                    key.as_str(),
                    "messages"
                        | "inbox"
                        | "bodies"
                        | "body"
                        | "secrets"
                        | "private"
                        | "result"
                        | "evidence"
                        | "reason"
                        | "reasons"
                ) {
                    continue;
                }
                visible.insert(key, sanitize_board(value));
            }
            Value::Object(visible)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sanitize_board).collect()),
        other => other,
    }
}

fn sanitize_plan_history(value: &Value) -> Vec<Value> {
    let Some(entries) = value.as_array() else {
        return Vec::new();
    };
    let start = entries.len().saturating_sub(MAX_PLAN_HISTORY_REVISIONS);
    entries
        .iter()
        .skip(start)
        .filter_map(sanitize_plan_revision)
        .collect()
}

fn sanitize_plan_revision(value: &Value) -> Option<Value> {
    let object = value.as_object()?;
    let revision = object.get("revision")?.as_u64()?;
    if revision == 0 {
        return None;
    }
    let mut visible = Map::new();
    visible.insert("revision".into(), json!(revision));
    if let Some(hash) = object
        .get("inputHash")
        .and_then(Value::as_str)
        .filter(|hash| valid_sha256(hash))
    {
        visible.insert("inputHash".into(), json!(hash));
    }
    if let Some(reason) = object.get("reason").and_then(Value::as_str) {
        visible.insert(
            "reason".into(),
            Value::String(bounded_plan_text(reason, MAX_PLAN_REASON_BYTES)),
        );
    }
    for field in ["added", "removed", "changed"] {
        let ids = object.get(field).map_or_else(Vec::new, sanitize_plan_ids);
        visible.insert(field.into(), Value::Array(ids));
    }
    Some(Value::Object(visible))
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn bounded_plan_text(text: &str, limit: usize) -> String {
    let cleaned: String = text
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    if cleaned.len() <= limit {
        return cleaned;
    }
    if limit <= 3 {
        return cleaned[..cleaned.floor_char_boundary(limit)].to_owned();
    }
    let end = cleaned.floor_char_boundary(limit - 3);
    format!("{}...", &cleaned[..end])
}

fn sanitize_plan_ids(value: &Value) -> Vec<Value> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .take(MAX_PLAN_CHANGE_IDS)
        .filter_map(Value::as_str)
        .map(|id| bounded_plan_text(id, MAX_PLAN_ID_BYTES))
        .filter(|id| !id.trim().is_empty())
        .map(Value::String)
        .collect()
}

/// Stage verified done write tasks in topological order inside a private temporary area.
/// The user worktree is never mutated and the result records an explicit recovery manifest.
/// # Errors
/// Reports invalid board state, ownership/base/path/link validation failures or patch conflicts.
pub fn stage(root: &Path, run_id: &str) -> Result<Value, String> {
    let dir = super::select_run(root, Some(run_id))?;
    let _lease = RunLock::acquire(&dir).map_err(|error| error.to_string())?;
    let journal_path = dir.journal_path();
    if !journal_path.is_file() {
        return Err("run has no team board to stage; team.create must run first".into());
    }
    let entries = wf_store::read_journal(&journal_path).map_err(|error| error.to_string())?;
    let board = wf_engine::team_status(&entries)?
        .ok_or("run has no team board to stage; team.create must run first")?;
    let config = RunConfig::load(&dir)?;
    let (stage_dir, manifest_path) = create_stage_dir(&dir)?;
    let manifest_display = manifest_path.to_string_lossy().into_owned();
    let mut manifest = initial_manifest(run_id, &manifest_display);
    let result = stage_inner(
        &dir,
        run_id,
        &entries,
        &board,
        &config,
        &stage_dir,
        &manifest_path,
        &mut manifest,
    );
    match result {
        Ok(report) => Ok(report),
        Err(error) => {
            let message = format!("{error}; manifest: {}", manifest_path.display());
            let pending = matches!(manifest["status"].as_str(), Some("validating" | "staging"));
            if pending {
                let status = if manifest["status"] == "validating" {
                    "invalid"
                } else {
                    "failed"
                };
                manifest["status"] = json!(status);
                manifest["errors"] = json!([error]);
                let _ = write_manifest(&manifest_path, &manifest);
            }
            Err(message)
        }
    }
}

fn create_stage_dir(dir: &RunDir) -> Result<(PathBuf, PathBuf), String> {
    let root = dir.path().join("team-stage");
    wf_store::refuse_links(&root).map_err(|error| error.to_string())?;
    // Leave headroom for libgit2's SHA-256 object names on Windows.
    fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let stage_dir = root.join(&id[..16]);
    fs::create_dir(&stage_dir).map_err(|error| error.to_string())?;
    #[cfg(unix)]
    set_private_dir(&stage_dir)?;
    let manifest = stage_dir.join("manifest.json");
    Ok((stage_dir, manifest))
}

fn initial_manifest(run_id: &str, manifest: &str) -> Value {
    json!({
        "schemaVersion": 1,
        "runId": run_id,
        "status": "validating",
        "baseCommit": Value::Null,
        "order": [],
        "stagingPath": Value::Null,
        "stagingDir": Value::Null,
        "manifestPath": manifest,
        "application": {"applied": false, "userWorktreeMutated": false},
        "tests": {"executed": [], "note": TESTS_NOTE},
        "validation": [],
        "conflicts": [],
        "tasks": [],
        "errors": [],
        "recovery": {"manifest": manifest, "staging": Value::Null, "sourceWorktrees": []}
    })
}

#[allow(clippy::too_many_arguments)] // Explicit staging context keeps the host operation auditable.
fn stage_inner(
    dir: &RunDir,
    run_id: &str,
    entries: &[JournalEntry],
    board: &Value,
    config: &RunConfig,
    stage_dir: &Path,
    manifest_path: &Path,
    manifest: &mut Value,
) -> Result<Value, String> {
    let parsed = parse_board(board)?;
    if parsed.tasks.is_empty() {
        return Err("no verified write tasks to stage".into());
    }
    let candidates = collect_worktrees(entries);
    let worktree_root = dir.path().join("worktrees");
    let context = StageContext {
        run_id,
        config,
        members: &parsed.members,
        candidates: &candidates,
        worktree_root: &worktree_root,
    };
    let mut used = BTreeSet::new();
    let mut expected_base = None;
    let mut outcomes = Vec::new();
    for task in &parsed.tasks {
        outcomes.push(validate_task(&context, task, &mut used, &mut expected_base));
    }
    let validations: Vec<Value> = outcomes
        .iter()
        .map(|outcome| outcome.validation.clone())
        .collect();
    manifest["validation"] = Value::Array(validations);
    if let Some(base) = expected_base {
        manifest["baseCommit"] = json!(base.to_string());
    }
    let errors: Vec<String> = outcomes
        .iter()
        .flat_map(|outcome| outcome.errors.iter().cloned())
        .collect();
    if !errors.is_empty() {
        manifest["status"] = json!("invalid");
        manifest["errors"] = json!(errors);
        write_manifest(manifest_path, manifest)?;
        return Err(errors.join("; "));
    }
    let plans: Vec<TaskPlan> = outcomes
        .into_iter()
        .filter_map(|outcome| outcome.plan)
        .collect();
    let order = topological_order(&parsed, &plans)?;
    let order_ids: Vec<&str> = order
        .iter()
        .map(|&index| plans[index].task.id.as_str())
        .collect();
    manifest["order"] = json!(order_ids);
    manifest["tasks"] = Value::Array(plans.iter().map(plan_manifest).collect());
    manifest["stagingDir"] = json!(stage_dir.to_string_lossy());
    manifest["stagingPath"] = json!(stage_dir.join("checkout").to_string_lossy());
    manifest["recovery"]["sourceWorktrees"] = Value::Array(
        plans
            .iter()
            .map(|plan| {
                json!({
                    "taskId": plan.task.id,
                    "path": plan.tree.path,
                    "branch": plan.tree.branch,
                    "baseCommit": plan.base_oid.to_string()
                })
            })
            .collect(),
    );
    manifest["status"] = json!("staging");
    write_manifest(manifest_path, manifest)?;
    match stage_plans(config, &plans, &order, stage_dir, manifest)? {
        StagingOutcome::Staged(checkout) => {
            manifest["status"] = json!("staged");
            manifest["stagingPath"] = json!(checkout.to_string_lossy());
            manifest["recovery"]["staging"] = json!(checkout.to_string_lossy());
            write_manifest(manifest_path, manifest)?;
            Ok(manifest.clone())
        }
        StagingOutcome::Conflict(conflict) => {
            let task_id = conflict["taskId"].as_str().unwrap_or("unknown");
            let reason = conflict["reason"].as_str().unwrap_or("conflict");
            manifest["status"] = json!("conflict");
            manifest["conflicts"] = json!([conflict]);
            write_manifest(manifest_path, manifest)?;
            Err(format!("team-stage conflict for task {task_id}: {reason}"))
        }
    }
}

fn parse_board(board: &Value) -> Result<ParsedBoard, String> {
    let object = board.as_object().ok_or("team board is not a JSON object")?;
    let members = parse_members(object.get("members"))?;
    let raw_tasks = object
        .get("tasks")
        .and_then(Value::as_array)
        .ok_or("team board has no tasks array")?;
    if raw_tasks.len() > MAX_BOARD_TASKS {
        return Err("team board exceeds the staging task limit".into());
    }
    let mut done_ids = BTreeSet::new();
    let mut tasks = Vec::new();
    for raw in raw_tasks {
        let id = raw
            .get("id")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or("team task has an invalid id")?;
        let state = raw
            .get("state")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("team task {id} has no state"))?;
        if state != "done" {
            continue;
        }
        if !done_ids.insert(id.to_owned()) {
            return Err(format!("duplicate done team task id: {id}"));
        }
        let write = raw
            .get("write")
            .and_then(Value::as_bool)
            .ok_or_else(|| format!("done task {id} has an invalid write flag"))?;
        if write {
            tasks.push(parse_stage_task(raw, id)?);
        }
    }
    Ok(ParsedBoard {
        tasks,
        done_ids,
        members,
    })
}

fn parse_members(value: Option<&Value>) -> Result<BTreeSet<String>, String> {
    let mut members = BTreeSet::new();
    let list = value
        .and_then(Value::as_array)
        .ok_or("team board has no members array")?;
    for member in list {
        let id = member
            .get("id")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or("team member has an invalid id")?;
        if !members.insert(id.to_owned()) {
            return Err(format!("duplicate team member id: {id}"));
        }
    }
    Ok(members)
}

fn parse_stage_task(raw: &Value, id: &str) -> Result<StageTask, String> {
    let owner = raw
        .get("owner")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("done task {id} has no owner"))?
        .to_owned();
    let raw_paths = raw
        .get("paths")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("done task {id} has no paths array"))?;
    let normalized_paths = raw_paths
        .iter()
        .map(|value| {
            let path = value
                .as_str()
                .ok_or_else(|| format!("done task {id} has a non-string path"))?;
            normalize_relative_path(path)
                .map_err(|error| format!("done task {id} has an invalid path {path:?}: {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let raw_deps = raw
        .get("dependsOn")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("done task {id} has no dependsOn array"))?;
    let depends_on = raw_deps
        .iter()
        .map(|value| {
            value
                .as_str()
                .filter(|dep| !dep.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| format!("done task {id} has an invalid dependency"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let priority = match raw.get("priority") {
        Some(value) => value
            .as_i64()
            .ok_or_else(|| format!("done task {id} has a non-integer priority"))?,
        None => 0,
    };
    let agent_id = raw
        .get("agentId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    Ok(StageTask {
        id: id.to_owned(),
        owner,
        normalized_paths,
        depends_on,
        priority,
        agent_id,
    })
}

fn normalize_relative_path(raw: &str) -> Result<String, String> {
    if raw.is_empty() || raw.len() > 4096 || raw.contains('\0') {
        return Err("path is empty or too long".into());
    }
    let replaced = raw.replace('\\', "/");
    if replaced.starts_with('/') {
        return Err("path must be relative".into());
    }
    let mut parts = Vec::new();
    for segment in replaced.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err("path traversal is not allowed".into());
        }
        if !safe_component(segment) {
            return Err("path contains a prohibited component".into());
        }
        parts.push(segment.to_owned());
    }
    if parts.is_empty() {
        return Err("path has no components".into());
    }
    Ok(parts.join("/"))
}

fn safe_component(name: &str) -> bool {
    !(name.eq_ignore_ascii_case(".git")
        || name.ends_with(['.', ' '])
        || name.contains([':', '\\', '/', '\0'])
        || cfg!(windows) && windows_reserved(name))
}

fn windows_reserved(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    base.starts_with("GIT~")
        || matches!(
            base.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        || base
            .strip_prefix("COM")
            .or_else(|| base.strip_prefix("LPT"))
            .is_some_and(|suffix| {
                matches!(
                    suffix,
                    "0" | "1"
                        | "2"
                        | "3"
                        | "4"
                        | "5"
                        | "6"
                        | "7"
                        | "8"
                        | "9"
                        | "\u{b9}"
                        | "\u{b2}"
                        | "\u{b3}"
                )
            })
}

fn collect_worktrees(entries: &[JournalEntry]) -> Vec<WorktreeCandidate> {
    entries
        .iter()
        .filter_map(|entry| {
            if let JournalEntry::AgentFinished {
                agent_id,
                outcome:
                    AgentOutcome::Completed {
                        worktree: Some(tree),
                        ..
                    },
                ..
            } = entry
                && tree.changed
            {
                Some(WorktreeCandidate {
                    tree: tree.clone(),
                    agent_id: agent_id.clone(),
                })
            } else {
                None
            }
        })
        .collect()
}
fn associate_task<'a>(
    task: &StageTask,
    candidates: &'a [WorktreeCandidate],
    used: &BTreeSet<PathBuf>,
) -> Result<&'a WorktreeCandidate, String> {
    // Agent-produced text, branch suffixes and labels never establish ownership.
    let id = task
        .agent_id
        .as_deref()
        .ok_or_else(|| format!("task {} has no recorded agent ID", task.id))?;
    let matched: Vec<_> = candidates
        .iter()
        .filter(|c| c.agent_id == id && !used.contains(&c.tree.path))
        .collect();
    unique_candidate(&matched, &task.id)
}
fn unique_candidate<'a>(
    matches: &[&'a WorktreeCandidate],
    task_id: &str,
) -> Result<&'a WorktreeCandidate, String> {
    match matches {
        [candidate] => Ok(*candidate),
        [] => Err(format!(
            "task {task_id} has no associated run-owned worktree"
        )),
        _ => Err(format!("task {task_id} has ambiguous associated worktrees")),
    }
}

fn validate_task(
    context: &StageContext<'_>,
    task: &StageTask,
    used: &mut BTreeSet<PathBuf>,
    expected_base: &mut Option<git2::Oid>,
) -> TaskOutcome {
    let mut errors = Vec::new();
    let owner_ok = context.members.contains(&task.owner);
    if !owner_ok {
        errors.push(format!(
            "task {} owner '{}' is not a team member",
            task.id, task.owner
        ));
    }
    let mut validation = json!({
        "taskId": task.id,
        "owner": owner_ok,
        "worktree": false,
        "branch": false,
        "base": false,
        "paths": false,
        "links": false,
        "patch": "pending"
    });
    let candidate = match associate_task(task, context.candidates, used) {
        Ok(candidate) => candidate,
        Err(error) => {
            errors.push(error);
            validation["patch"] = json!("invalid");
            return TaskOutcome {
                plan: None,
                validation,
                errors,
            };
        }
    };
    used.insert(candidate.tree.path.clone());
    let branch_ok = match check_branch(&candidate.tree.branch, context.run_id) {
        Ok(()) => true,
        Err(error) => {
            errors.push(format!("task {} {error}", task.id));
            false
        }
    };
    let worktree_ok = match check_owned_path(&candidate.tree.path, context.worktree_root) {
        Ok(()) => true,
        Err(error) => {
            errors.push(format!("task {} {error}", task.id));
            false
        }
    };
    let links_ok = worktree_ok
        && match validate_no_links(&candidate.tree.path) {
            Ok(()) => true,
            Err(error) => {
                errors.push(format!("task {} {error}", task.id));
                false
            }
        };
    let base_result = if worktree_ok && links_ok && branch_ok && owner_ok {
        check_base(context.config, &candidate.tree, expected_base)
    } else {
        Err("worktree path is not usable".into())
    };
    let (base_ok, base_oid) = match base_result {
        Ok(oid) => (true, Some(oid)),
        Err(error) => {
            errors.push(format!("task {} {error}", task.id));
            (false, None)
        }
    };
    validation["worktree"] = json!(worktree_ok);
    validation["branch"] = json!(branch_ok);
    validation["links"] = json!(links_ok);
    validation["base"] = json!(base_ok);
    let plan = if errors.is_empty() && base_ok {
        base_oid
            .and_then(|oid| build_plan(context, task, candidate, oid, &mut validation, &mut errors))
    } else {
        None
    };
    if !errors.is_empty() {
        validation["patch"] = json!("invalid");
    }
    TaskOutcome {
        plan: if errors.is_empty() { plan } else { None },
        validation,
        errors,
    }
}

fn build_plan(
    context: &StageContext<'_>,
    task: &StageTask,
    candidate: &WorktreeCandidate,
    base_oid: git2::Oid,
    validation: &mut Value,
    errors: &mut Vec<String>,
) -> Option<TaskPlan> {
    let patch = match crate::repo::git::preserved_patch(
        &context.config.cwd,
        context.worktree_root,
        &candidate.tree,
        MAX_PATCH_BYTES,
        true,
    ) {
        Ok(patch) if !patch.truncated => patch,
        Ok(_) => {
            errors.push(format!("task {} patch exceeds 64 MiB", task.id));
            return None;
        }
        Err(error) => {
            errors.push(format!("task {} worktree: {error}", task.id));
            return None;
        }
    };
    let raw_files = patch.files.clone().unwrap_or_default();
    let changed = match validate_changed_paths(task, &raw_files) {
        Ok(changed) => changed,
        Err(error) => {
            errors.push(error);
            validation["paths"] = json!(false);
            return None;
        }
    };
    if let Err(error) = reject_link_entries(context.config, base_oid, &changed) {
        errors.push(format!("task {} {error}", task.id));
        validation["links"] = json!(false);
        return None;
    }
    validation["paths"] = json!(true);
    validation["patch"] = json!("ready");
    Some(TaskPlan {
        task: task.clone(),
        tree: candidate.tree.clone(),
        patch,
        changed_paths: changed,
        base_oid,
    })
}

fn validate_changed_paths(
    task: &StageTask,
    raw_files: &BTreeSet<String>,
) -> Result<Vec<String>, String> {
    let mut changed = Vec::new();
    let mut aliases = BTreeSet::new();
    for raw in raw_files {
        let path = normalize_relative_path(raw)
            .map_err(|error| format!("task {} changed path {raw:?}: {error}", task.id))?;
        if !aliases.insert(path.to_lowercase()) {
            return Err(format!(
                "task {} has case-aliased changed paths including {path}",
                task.id
            ));
        }
        changed.push(path);
    }
    changed.sort();
    if !changed.is_empty() {
        for path in &changed {
            if !task
                .normalized_paths
                .iter()
                .any(|declared| path_within(path, declared))
            {
                return Err(format!(
                    "task {} changes outside declared paths: {path}",
                    task.id
                ));
            }
        }
    }
    Ok(changed)
}

fn path_within(path: &str, declared: &str) -> bool {
    let path = path.to_lowercase();
    let declared = declared.to_lowercase();
    path == declared
        || path
            .strip_prefix(&declared)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn check_branch(branch: &str, run_id: &str) -> Result<(), String> {
    let prefix = format!("codex-wf/{run_id}/");
    let owned = branch.starts_with(&prefix)
        && branch.len() <= 256
        && branch
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'/'));
    if owned {
        Ok(())
    } else {
        Err(format!(
            "worktree branch is not owned by this run: {branch}"
        ))
    }
}

fn check_owned_path(path: &Path, worktree_root: &Path) -> Result<(), String> {
    if !worktree_root.exists() {
        return Err("run worktree directory is missing".into());
    }
    wf_store::refuse_links(worktree_root).map_err(|error| error.to_string())?;
    let root = worktree_root
        .canonicalize()
        .map_err(|error| format!("worktree root: {error}"))?;
    wf_store::refuse_links(path).map_err(|error| error.to_string())?;
    let candidate = path
        .canonicalize()
        .map_err(|error| format!("worktree path: {error}"))?;
    if candidate.parent() != Some(root.as_path()) {
        return Err("worktree is outside the run-owned worktree directory".into());
    }
    Ok(())
}

fn validate_no_links(root: &Path) -> Result<(), String> {
    let mut pending = vec![root.to_path_buf()];
    let mut count = 0usize;
    while let Some(path) = pending.pop() {
        count = count.saturating_add(1);
        if count > MAX_WORKTREE_ENTRIES {
            return Err("worktree exceeds the link inspection limit".into());
        }
        let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
        if wf_core::is_symlink_metadata(&metadata) {
            return Err(format!(
                "linked path rejected in worktree: {}",
                path.display()
            ));
        }
        if metadata.is_dir() {
            for entry in fs::read_dir(&path).map_err(|error| error.to_string())? {
                pending.push(entry.map_err(|error| error.to_string())?.path());
            }
        } else if !metadata.is_file() {
            return Err(format!(
                "unsupported entry type in worktree: {}",
                path.display()
            ));
        }
    }
    Ok(())
}

fn check_base(
    config: &RunConfig,
    tree: &WorktreeInfo,
    expected_base: &mut Option<git2::Oid>,
) -> Result<git2::Oid, String> {
    let raw = tree
        .base_commit
        .as_deref()
        .ok_or("worktree has no recorded base commit")?;
    let repo = git2::Repository::discover(&config.cwd)
        .map_err(|error| format!("base repository: {error}"))?;
    let oid = parse_base_oid(&repo, raw)?;
    repo.find_commit(oid)
        .map_err(|error| format!("base commit {oid} is missing: {error}"))?;
    if let Some(expected) = expected_base
        && *expected != oid
    {
        return Err(format!(
            "base commit mismatch: expected {expected}, found {oid}"
        ));
    }
    let worktree_repo = git2::Repository::open(&tree.path)
        .map_err(|error| format!("worktree repository: {error}"))?;
    let head = worktree_repo
        .head()
        .and_then(|head| head.peel_to_commit())
        .map(|commit| commit.id())
        .map_err(|error| format!("worktree head: {error}"))?;
    if head != oid
        && !worktree_repo
            .graph_descendant_of(head, oid)
            .map_err(|error| error.to_string())?
    {
        return Err("worktree head is not based on the recorded exact base commit".into());
    }
    if expected_base.is_none() {
        *expected_base = Some(oid);
    }
    Ok(oid)
}

fn parse_base_oid(repo: &git2::Repository, raw: &str) -> Result<git2::Oid, String> {
    let expected = if matches!(repo.object_format(), git2::ObjectFormat::Sha256) {
        64
    } else {
        40
    };
    if raw.len() != expected || !raw.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("worktree base commit must be an exact full object id".into());
    }
    git2::Oid::from_str_ext(raw, repo.object_format())
        .map_err(|error| format!("invalid base commit: {error}"))
}

fn reject_link_entries(
    config: &RunConfig,
    base_oid: git2::Oid,
    changed: &[String],
) -> Result<(), String> {
    let repo = git2::Repository::discover(&config.cwd)
        .map_err(|error| format!("base repository: {error}"))?;
    let commit = repo
        .find_commit(base_oid)
        .map_err(|error| format!("base commit: {error}"))?;
    let tree = commit
        .tree()
        .map_err(|error| format!("base tree: {error}"))?;
    for path in changed {
        if let Ok(entry) = tree.get_path(Path::new(path))
            && entry.filemode() == 0o120_000
        {
            return Err(format!("link entry rejected in base tree: {path}"));
        }
    }
    Ok(())
}

fn topological_order(parsed: &ParsedBoard, plans: &[TaskPlan]) -> Result<Vec<usize>, String> {
    let mut by_id = BTreeMap::new();
    for (index, plan) in plans.iter().enumerate() {
        by_id.insert(plan.task.id.as_str(), index);
    }
    let mut indegree = vec![0usize; plans.len()];
    let mut edges: Vec<Vec<usize>> = vec![Vec::new(); plans.len()];
    for (index, plan) in plans.iter().enumerate() {
        for dep in &plan.task.depends_on {
            if !parsed.done_ids.contains(dep) {
                return Err(format!(
                    "task {} depends on task {dep} which is not verified done",
                    plan.task.id
                ));
            }
            if let Some(&dep_index) = by_id.get(dep.as_str()) {
                edges[dep_index].push(index);
                indegree[index] = indegree[index].saturating_add(1);
            }
        }
    }
    let mut ready: Vec<usize> = (0..plans.len()).filter(|&i| indegree[i] == 0).collect();
    let mut order = Vec::with_capacity(plans.len());
    while !ready.is_empty() {
        ready.sort_by(|&a, &b| {
            plans[b]
                .task
                .priority
                .cmp(&plans[a].task.priority)
                .then_with(|| plans[a].task.id.cmp(&plans[b].task.id))
        });
        let next = ready.remove(0);
        order.push(next);
        for &target in &edges[next] {
            indegree[target] = indegree[target].saturating_sub(1);
            if indegree[target] == 0 {
                ready.push(target);
            }
        }
    }
    if order.len() != plans.len() {
        return Err("team task dependencies contain a cycle".into());
    }
    Ok(order)
}

fn plan_manifest(plan: &TaskPlan) -> Value {
    json!({
        "taskId": plan.task.id,
        "owner": plan.task.owner,
        "branch": plan.tree.branch,
        "worktreePath": plan.tree.path,
        "baseCommit": plan.base_oid.to_string(),
        "declaredPaths": plan.task.normalized_paths,
        "changedPaths": plan.changed_paths,
        "patch": "ready"
    })
}

fn stage_plans(
    config: &RunConfig,
    plans: &[TaskPlan],
    order: &[usize],
    stage_dir: &Path,
    manifest: &mut Value,
) -> Result<StagingOutcome, String> {
    let Some(first) = plans.first() else {
        return Err("no verified tasks to stage".into());
    };
    let source = git2::Repository::discover(&config.cwd)
        .map_err(|error| format!("source repository: {error}"))?;
    let checkout = stage_dir.join("checkout");
    let staging = create_staging_repo(&source, first.base_oid, &checkout)?;
    let mut applied_paths = BTreeSet::new();
    for &index in order {
        let plan = &plans[index];
        if let Some(conflict) = path_conflict(plan, &applied_paths) {
            return Ok(StagingOutcome::Conflict(conflict));
        }
        if let Err(error) = apply_patch(&staging, &plan.patch.bytes) {
            return Ok(StagingOutcome::Conflict(json!({
                "taskId": plan.task.id,
                "reason": error,
                "paths": plan.changed_paths
            })));
        }
        for path in &plan.changed_paths {
            applied_paths.insert(path.to_lowercase());
        }
        if let Some(tasks) = manifest["tasks"].as_array_mut()
            && let Some(entry) = tasks.get_mut(index)
        {
            entry["patch"] = json!("applied");
        }
    }
    validate_no_links(&checkout)?;
    let statuses = staging
        .statuses(None)
        .map_err(|error| format!("staged status: {error}"))?;
    if statuses.iter().any(|entry| entry.status().is_conflicted()) {
        let task_id = order
            .last()
            .and_then(|&index| plans.get(index))
            .map_or_else(String::new, |plan| plan.task.id.clone());
        return Ok(StagingOutcome::Conflict(json!({
            "taskId": task_id,
            "reason": "staged checkout contains unresolved conflicts",
            "paths": []
        })));
    }
    Ok(StagingOutcome::Staged(checkout))
}

fn path_conflict(plan: &TaskPlan, applied: &BTreeSet<String>) -> Option<Value> {
    let conflicts: Vec<String> = plan
        .changed_paths
        .iter()
        .filter(|path| applied.contains(&path.to_lowercase()))
        .cloned()
        .collect();
    if conflicts.is_empty() {
        None
    } else {
        Some(json!({
            "taskId": plan.task.id,
            "reason": format!("overlapping changed paths: {}", conflicts.join(", ")),
            "paths": conflicts
        }))
    }
}

fn create_staging_repo(
    source: &git2::Repository,
    base: git2::Oid,
    checkout: &Path,
) -> Result<git2::Repository, String> {
    let staging = init_staging_repo(source, checkout)?;
    let commit = source
        .find_commit(base)
        .map_err(|error| format!("base commit: {error}"))?;
    let mut seen = BTreeSet::new();
    copy_object(source, &staging, base, &mut seen)?;
    copy_tree(source, &staging, commit.tree_id(), &mut seen)?;
    let copied = staging
        .find_commit(base)
        .map_err(|error| format!("staged base commit: {error}"))?;
    staging
        .set_head_detached(base)
        .map_err(|error| format!("staging HEAD: {error}"))?;
    staging
        .reset(copied.as_object(), git2::ResetType::Hard, None)
        .map_err(|error| format!("staging checkout: {error}"))?;
    drop(copied);
    Ok(staging)
}

fn init_staging_repo(
    source: &git2::Repository,
    checkout: &Path,
) -> Result<git2::Repository, String> {
    let mut options = git2::RepositoryInitOptions::new();
    options.object_format(source.object_format());
    git2::Repository::init_opts(checkout, &options)
        .map_err(|error| format!("staging repository: {error}"))
}

fn copy_tree(
    source: &git2::Repository,
    target: &git2::Repository,
    tree_oid: git2::Oid,
    seen: &mut BTreeSet<git2::Oid>,
) -> Result<(), String> {
    copy_object(source, target, tree_oid, seen)?;
    let tree = source
        .find_tree(tree_oid)
        .map_err(|error| format!("source tree: {error}"))?;
    for entry in &tree {
        if entry.filemode() == 0o120_000 {
            return Err("symbolic links in the base checkout are unsupported".into());
        }
        match entry.kind() {
            Some(git2::ObjectType::Tree) => copy_tree(source, target, entry.id(), seen)?,
            Some(git2::ObjectType::Blob) => copy_object(source, target, entry.id(), seen)?,
            Some(git2::ObjectType::Commit) => {}
            _ => return Err("unsupported Git tree entry during staging".into()),
        }
    }
    Ok(())
}

fn copy_object(
    source: &git2::Repository,
    target: &git2::Repository,
    oid: git2::Oid,
    seen: &mut BTreeSet<git2::Oid>,
) -> Result<(), String> {
    if !seen.insert(oid) {
        return Ok(());
    }
    let source_odb = source.odb().map_err(|error| error.to_string())?;
    let object = source_odb
        .read(oid)
        .map_err(|error| format!("source object {oid}: {error}"))?;
    let target_odb = target.odb().map_err(|error| error.to_string())?;
    let written = target_odb
        .write(object.kind(), object.data())
        .map_err(|error| format!("staged object {oid}: {error}"))?;
    if written != oid {
        return Err("repository object format is not supported for staging".into());
    }
    Ok(())
}

fn apply_patch(repo: &git2::Repository, bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Ok(());
    }
    let diff = git2::Diff::from_buffer(bytes).map_err(|error| format!("invalid patch: {error}"))?;
    repo.apply(&diff, git2::ApplyLocation::Both, None)
        .map_err(|error| format!("patch does not apply cleanly: {error}"))
}

fn write_manifest(path: &Path, manifest: &Value) -> Result<(), String> {
    crate::runner::write_json(path, manifest)?;
    #[cfg(unix)]
    set_private_file(path)?;
    Ok(())
}

#[cfg(unix)]
fn set_private_dir(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|error| error.to_string())
}

#[cfg(unix)]
fn set_private_file(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests;
