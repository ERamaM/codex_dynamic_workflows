//! Explicit, caller-bound authorization for reactive workflow rules (M21-T5).
mod action;
mod channel;
mod state;

use crate::commands;
use serde_json::{Value, json};
use std::path::Path;

const MAX_OPAQUE_BYTES: usize = 1024;
const MAX_ID_BYTES: usize = 256;

struct Call<'a> {
    root: &'a Path,
    owner: &'a str,
    project: &'a Path,
    session: &'a str,
}

struct LaunchDetails<'a> {
    id: &'a str,
    cursor: u64,
    event_id: &'a str,
    workflow: &'a str,
}

/// Authorize an explicit automation rule for a registered workflow and create its subscription.
/// # Errors
/// Rejects malformed requests, unregistered workflows, digest/sandbox/args mismatches,
/// expired rules, unsafe paths and channel dispatch failures.
pub fn authorize(
    root: &Path,
    owner: &str,
    project: &Path,
    session: &str,
    req: &Value,
    now_ms: u64,
) -> Result<Value, String> {
    let call = Call {
        root,
        owner,
        project,
        session,
    };
    validate_context(&call)?;
    let object = req
        .as_object()
        .ok_or_else(|| "authorize request must be a JSON object".to_owned())?;
    if object.get("op").and_then(Value::as_str) != Some("create") {
        return Err("authorize requires op=create".into());
    }
    let id = parse_id(object.get("id"))?;
    let expires = object
        .get("expiresAt")
        .and_then(Value::as_u64)
        .ok_or_else(|| "expiresAt must be a UTC millisecond integer".to_owned())?;
    check_expiry(expires, now_ms)?;
    let raw_action = object.get("action").ok_or_else(|| {
        "explicit action with workflow, digest, sandbox and args is required".to_owned()
    })?;
    let spec = action::validate_for_authorize(root, project, raw_action)?;
    let mut normalized = req.clone();
    normalized["action"] = spec.to_json();
    normalized["id"] = Value::String(id);
    wf_watch::channels::dispatch(root, owner, project, session, &normalized, now_ms)
}

/// Revalidate and execute one pending event cursor for an explicitly authorized automation rule.
/// # Errors
/// Rejects unauthorized, expired, paused, duplicate, ambiguous, looping or already-active rules,
/// and reports workflow launch failures without bypassing the command API.
pub fn trigger(
    root: &Path,
    owner: &str,
    project: &Path,
    session: &str,
    req: &Value,
    now_ms: u64,
) -> Result<Value, String> {
    trigger_with(
        root,
        owner,
        project,
        session,
        req,
        now_ms,
        commands::launch_runner,
    )
}

/// Same as [`trigger`] with an injectable launcher for offline tests.
/// # Errors
/// Reports the same validation, lease, duplicate, loop and launch failures as [`trigger`].
pub fn trigger_with<F>(
    root: &Path,
    owner: &str,
    project: &Path,
    session: &str,
    req: &Value,
    now_ms: u64,
    launcher: F,
) -> Result<Value, String>
where
    F: FnOnce(&wf_store::RunDir) -> Result<u32, String>,
{
    let call = Call {
        root,
        owner,
        project,
        session,
    };
    validate_context(&call)?;
    let (id, cursor) = parse_trigger_request(req)?;
    let subscription = channel::show(&call, &id, now_ms)?;
    let expires = subscription
        .get("expiresAt")
        .and_then(Value::as_u64)
        .ok_or_else(|| "subscription expiry is missing".to_owned())?;
    check_expiry(expires, now_ms)?;
    let action_value = subscription
        .get("action")
        .ok_or_else(|| "subscription has no authorized action".to_owned())?;
    let event = channel::fetch_pending_event(&call, &id, cursor, now_ms)?;
    let event_id = parse_event_id(&event)?;
    let _lease = state::RuleLease::try_acquire(root, &id)?;
    let mut rule_state = state::load(root, &id)?;
    prepare_state(root, &mut rule_state)?;
    verify_event(&rule_state, &id, action_value, cursor, &event_id, &event)?;
    let parsed = match action::parse_action(action_value) {
        Ok(parsed) => parsed,
        Err(error) => {
            channel::pause_quietly(&call, &id, now_ms);
            return Err(format!("rule authorization failed: {error}"));
        }
    };
    let (spec, validated) = match action::validate_and_inspect(root, project, &parsed) {
        Ok(pair) => pair,
        Err(error) => {
            channel::pause_quietly(&call, &id, now_ms);
            return Err(format!("rule authorization failed: {error}"));
        }
    };
    verify_revocation(&call, &id, action_value, expires, now_ms)?;
    rule_state.launching = Some(state::LaunchMarker {
        cursor,
        event_id: event_id.clone(),
        workflow: spec.workflow.clone(),
    });
    state::save(root, &id, &rule_state)?;
    finish_launch(
        root,
        &LaunchDetails {
            id: &id,
            cursor,
            event_id: &event_id,
            workflow: &spec.workflow,
        },
        &mut rule_state,
        validated,
        launcher,
    )
}

fn prepare_state(root: &Path, rule_state: &mut state::RuleState) -> Result<(), String> {
    if rule_state.launching.is_some() {
        return Err("rule has an ambiguous unfinished launch; manual recovery is required".into());
    }
    if let Some(active) = rule_state.active.clone() {
        if state::active_is_terminal(root, &active)? {
            rule_state.active = None;
        } else {
            return Err("rule already has an active execution; active cap is one".into());
        }
    }
    Ok(())
}

fn verify_event(
    rule_state: &state::RuleState,
    id: &str,
    action: &Value,
    cursor: u64,
    event_id: &str,
    event: &Value,
) -> Result<(), String> {
    if rule_state.is_processed(cursor, event_id) {
        return Err("event cursor was already processed; refusing duplicate launch".into());
    }
    let workflow = action
        .get("workflow")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let runs = rule_state.known_runs();
    if state::is_causal_loop(event, id, workflow, &runs) {
        return Err("event causality forms a loop with this rule; refusing launch".into());
    }
    Ok(())
}

fn verify_revocation(
    call: &Call<'_>,
    id: &str,
    action: &Value,
    expires: u64,
    now_ms: u64,
) -> Result<(), String> {
    let current = channel::show(call, id, now_ms)
        .map_err(|error| format!("rule authorization revoked before launch: {error}"))?;
    if current.get("action") != Some(action) {
        return Err("rule action changed before launch; refusing execution".into());
    }
    if current.get("expiresAt").and_then(Value::as_u64) != Some(expires) {
        return Err("rule expiry changed before launch; refusing execution".into());
    }
    Ok(())
}

fn finish_launch<F>(
    root: &Path,
    details: &LaunchDetails<'_>,
    rule_state: &mut state::RuleState,
    validated: crate::mcp::ValidatedWorkflow,
    launcher: F,
) -> Result<Value, String>
where
    F: FnOnce(&wf_store::RunDir) -> Result<u32, String>,
{
    match validated.launch(launcher) {
        Ok(run_id) => {
            rule_state.launching = None;
            rule_state.active = Some(state::ActiveRule {
                cursor: details.cursor,
                event_id: details.event_id.to_owned(),
                workflow: details.workflow.to_owned(),
                run_id: run_id.clone(),
            });
            rule_state.remember_processed(details.cursor, details.event_id, &run_id);
            rule_state.remember_run(&run_id);
            if let Err(error) = state::save(root, details.id, rule_state) {
                return Err(format!(
                    "workflow launched as {run_id} but rule state could not be persisted; manual recovery required: {error}"
                ));
            }
            Ok(json!({
                "id": details.id,
                "cursor": details.cursor,
                "runId": run_id,
                "workflow": details.workflow,
                "status": "launched",
                "triggered": true
            }))
        }
        Err(error) => {
            rule_state.launching = None;
            let _ = state::save(root, details.id, rule_state);
            Err(format!("workflow launch failed: {error}"))
        }
    }
}

fn parse_trigger_request(req: &Value) -> Result<(String, u64), String> {
    let object = req
        .as_object()
        .ok_or_else(|| "trigger request must be a JSON object".to_owned())?;
    for key in object.keys() {
        if !matches!(key.as_str(), "id" | "cursor" | "op") {
            return Err(format!("trigger request has unknown field: {key}"));
        }
    }
    if let Some(op) = object.get("op")
        && op.as_str() != Some("trigger")
    {
        return Err("trigger request op must be trigger".into());
    }
    let id = parse_id(object.get("id"))?;
    let cursor = object
        .get("cursor")
        .and_then(Value::as_u64)
        .ok_or_else(|| "trigger cursor must be an unsigned integer".to_owned())?;
    Ok((id, cursor))
}

fn parse_event_id(event: &Value) -> Result<String, String> {
    let value = event
        .get("eventId")
        .and_then(Value::as_str)
        .ok_or_else(|| "pending event is missing eventId".to_owned())?;
    validate_opaque("eventId", value)?;
    Ok(value.to_owned())
}

fn parse_id(value: Option<&Value>) -> Result<String, String> {
    let id = value
        .and_then(Value::as_str)
        .ok_or_else(|| "subscription id must be a string".to_owned())?;
    if id.is_empty()
        || id.len() > MAX_ID_BYTES
        || id.chars().any(char::is_control)
        || id.trim().is_empty()
    {
        return Err("subscription id is invalid".into());
    }
    Ok(id.to_owned())
}

fn validate_opaque(name: &str, value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > MAX_OPAQUE_BYTES
        || value.trim().is_empty()
        || value.chars().any(char::is_control)
    {
        return Err(format!("invalid {name}"));
    }
    Ok(())
}

fn validate_context(call: &Call<'_>) -> Result<(), String> {
    if call.root.as_os_str().is_empty() {
        return Err("state root is required".into());
    }
    validate_opaque("owner", call.owner)?;
    validate_opaque("session", call.session)?;
    if !call.project.is_absolute() || !call.project.is_dir() {
        return Err("project must be an existing absolute directory".into());
    }
    wf_store::refuse_links(call.project)
        .map_err(|error| format!("project path is unsafe: {error}"))?;
    Ok(())
}

fn check_expiry(expires: u64, now_ms: u64) -> Result<(), String> {
    if expires <= now_ms {
        return Err("subscription expiry must be in the future".into());
    }
    Ok(())
}
