use crate::{commands, runner};
use serde_json::{Value, json};
use wf_core::AgentOutcome;
use wf_store::RunDir;
use wf_tui::{AgentState, RunModel};

const INLINE_LIMIT: u64 = 64 * 1024;

/// Read the current envelope, keeping large results on disk and unknown usage explicit.
/// # Errors
/// Reports corrupt state/events or a missing durable large result.
pub fn result_envelope(dir: &RunDir) -> Result<Value, String> {
    let state = runner::status(dir)?;
    let mut model = RunModel::default();
    for event in wf_store::read_events(dir).map_err(|e| e.to_string())? {
        model.apply(&event);
    }
    let active = matches!(state.status.as_str(), "running" | "paused" | "prepared");
    let mut counts = json!({"running":0,"queued":0,"completed":0,"failed":0,"stopped":0});
    let mut failures = vec![];
    let mut worktrees = vec![];
    let mut usage = model.previous_usage;
    let mut unknown = model.previous_unknown_usage;
    for agent in model.agents.values() {
        let key = match agent.state {
            AgentState::Running => "running",
            AgentState::Queued => "queued",
            AgentState::Completed => "completed",
            AgentState::Failed => "failed",
            AgentState::Stopped => "stopped",
        };
        counts[key] = json!(counts[key].as_u64().unwrap_or(0).saturating_add(1));
        if !agent.reused {
            usage.accumulate(agent.usage);
            if !agent.usage_known {
                unknown += 1;
            }
        }
        match &agent.outcome {
            Some(AgentOutcome::Failed { reason, .. }) => {
                failures.push(json!({"id":agent.id,"reason":reason}));
            }
            Some(AgentOutcome::Completed {
                worktree: Some(tree),
                ..
            }) if tree.path.exists() => worktrees
                .push(json!({"path":tree.path,"branch":tree.branch,"changed":tree.changed})),
            _ => {}
        }
    }
    let (result, result_path) = if active {
        (Value::Null, None)
    } else if let Some(result) = model.result {
        if serde_json::to_vec(&result)
            .map_err(|e| e.to_string())?
            .len() as u64
            > INLINE_LIMIT
        {
            if !dir.result_path().is_file() {
                return Err("large result is not durable yet; retry workflow_result".into());
            }
            (Value::Null, Some(dir.result_path()))
        } else {
            (result, None)
        }
    } else {
        durable_if_current(dir, &state.status)?
    };
    let mut limits = model.limits;
    if unknown > 0 {
        limits.push(format!(
            "Token usage unavailable for {unknown} agents; known usage is a lower bound."
        ));
    }
    let config = runner::RunConfig::load(dir)?;
    let budget = config.budget;
    let notification = super::completion::notification(dir)?;
    let mode = config.budget_mode();
    let spent = usage.total(mode);
    let total = usage.gross_total();
    let summary = wf_store::summary::build(dir, &state.status)?;
    Ok(json!({
        "runId":commands::run_id(dir)?, "status":state.status, "paused":state.paused,
        "result":result,"resultPath":result_path,"agents":counts,"limits":limits,
        "failures":failures,"worktrees":worktrees,"children":wf_engine::child_records(dir.path())?,
        "tokens":{"inputKnown":usage.input,"outputKnown":usage.output,"totalKnown":total,"total":if unknown==0 {Some(total)} else {None},"usage":usage.breakdown(),"agentsWithUnknownUsage":unknown},
        "budget":{"total":budget,"mode":mode,"spentKnown":spent,"remaining":if unknown==0 {budget.map(|n|n.saturating_sub(spent))} else {None},"usageComplete":unknown==0,"exhausted":budget.is_some_and(|n|spent>=n),"policy":"Stops new agents at known token ceiling; active agents can overshoot. Missing usage prevents exact enforcement."},
        "notification":notification,
        "paths":{"run":dir.path(),"events":dir.events_path(),"journal":dir.journal_path(),"result":dir.result_path()},
        "summary":summary,
    }))
}

fn durable_if_current(
    dir: &RunDir,
    status: &str,
) -> Result<(Value, Option<std::path::PathBuf>), String> {
    let path = dir.result_path();
    if !path.is_file() || status == "interrupted" {
        return Ok((Value::Null, None));
    }
    let size = std::fs::metadata(&path)
        .map_err(|error| error.to_string())?
        .len();
    if size > INLINE_LIMIT {
        return Ok((Value::Null, Some(path)));
    }
    let durable: wf_engine::RunOutput = runner::read_json(&dir.result_path())?;
    Ok((
        if runner::terminal_status(&durable.status) == status {
            durable.result
        } else {
            Value::Null
        },
        None,
    ))
}
