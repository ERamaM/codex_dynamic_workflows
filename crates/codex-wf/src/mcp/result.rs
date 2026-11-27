use crate::{commands, runner};
use serde_json::{Value, json};
use wf_core::AgentOutcome;
use wf_store::RunDir;
use wf_tui::{AgentState, RunModel};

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
    let mut input = 0_u64;
    let mut output = 0_u64;
    let mut unknown = 0_usize;
    for agent in model.agents.values() {
        let key = match agent.state {
            AgentState::Running => "running",
            AgentState::Queued => "queued",
            AgentState::Completed => "completed",
            AgentState::Failed => "failed",
            AgentState::Stopped => "stopped",
        };
        counts[key] = json!(counts[key].as_u64().unwrap_or(0).saturating_add(1));
        input = input.saturating_add(agent.input_tokens);
        output = output.saturating_add(agent.output_tokens);
        if !agent.usage_known {
            unknown += 1;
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
    let mut result = if active {
        Value::Null
    } else {
        model
            .result
            .map_or_else(|| durable_if_current(dir, &state.status), Ok)?
    };
    let mut result_path = None;
    if serde_json::to_vec(&result)
        .map_err(|e| e.to_string())?
        .len()
        > 64 * 1024
    {
        if !dir.result_path().is_file() {
            return Err("large result is not durable yet; retry workflow_result".into());
        }
        result_path = Some(dir.result_path());
        result = Value::Null;
    }
    let mut limits = model.limits;
    if unknown > 0 {
        limits.push(format!(
            "Token usage unavailable for {unknown} agents; known usage is a lower bound."
        ));
    }
    let config = runner::RunConfig::load(dir)?;
    let budget = config.budget;
    let notification = super::completion::notification(dir)?;
    let spent = input.saturating_add(output);
    Ok(json!({
        "runId":commands::run_id(dir)?, "status":state.status, "paused":state.paused,
        "result":result,"resultPath":result_path,"agents":counts,"limits":limits,
        "failures":failures,"worktrees":worktrees,"children":wf_engine::child_records(dir.path())?,
        "tokens":{"inputKnown":input,"outputKnown":output,"totalKnown":input.saturating_add(output),"total":if unknown==0 {Some(input.saturating_add(output))} else {None},"agentsWithUnknownUsage":unknown},
        "budget":{"total":budget,"spentKnown":spent,"remaining":if unknown==0 {budget.map(|n|n.saturating_sub(spent))} else {None},"usageComplete":unknown==0,"exhausted":budget.is_some_and(|n|spent>=n),"policy":"Stops new agents at known token ceiling; active agents can overshoot. Missing usage prevents exact enforcement."},
        "notification":notification,
        "paths":{"run":dir.path(),"events":dir.events_path(),"journal":dir.journal_path(),"result":dir.result_path()},
    }))
}

fn durable_if_current(dir: &RunDir, status: &str) -> Result<Value, String> {
    if !dir.result_path().is_file() || status == "interrupted" {
        return Ok(Value::Null);
    }
    let durable: wf_engine::RunOutput = runner::read_json(&dir.result_path())?;
    Ok(if runner::terminal_status(&durable.status) == status {
        durable.result
    } else {
        Value::Null
    })
}
