//! Bounded completion return over the existing MCP request, without waking or reviving a thread.
use crate::{commands, runner};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use wf_store::RunDir;

pub(super) fn notification(dir: &RunDir) -> Result<Value, String> {
    let config = runner::RunConfig::load(dir)?;
    Ok(if config.notification_session.is_some() {
        json!({"mode":"hosted-session","automatic":true,"delivery":dir.path().join("notification-delivery.json"),"message":"Id/status queued when idle; closing caller cancels pending delivery. Transport errors do not change workflow result."})
    } else {
        json!({"mode":"tool-wait","automatic":false,"waitTool":"workflow_wait","message":"Call workflow_wait now to receive completion and report the result in this turn. No idle-session push channel is available. For detached automatic notices use codex-wf session."})
    })
}

/// Return the durable result when execution ends, or a truthful bounded-wait state.
///
/// This does not start, approve, stop or resume anything. Dropping the future or
/// reaching the timeout leaves the independent runner untouched.
/// # Errors
/// Reports invalid ids, corrupt/missing run state, or a timeout above 50 seconds.
pub async fn wait_for_result(root: &Path, id: &str, timeout: Duration) -> Result<Value, String> {
    if timeout > Duration::from_secs(50) {
        return Err("workflow_wait timeout must be between 0 and 50 seconds".into());
    }
    let dir = commands::select_run(root, Some(id))?;
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        // Only read the small state while waiting; replay the event log once,
        // when responding, rather than for every local poll.
        let state = runner::status(&dir)?;
        let (_, reason) = classify(&state.status)?;
        let timed_out = reason == "running" && tokio::time::Instant::now() >= deadline;
        if reason != "running" || timed_out {
            let mut result = super::result_envelope(&dir)?;
            // Completion, pause or an explicit resume can race with replay.
            // Classify the newer envelope rather than returning stale flags.
            let (terminal, reason) =
                classify(result["status"].as_str().ok_or("missing workflow status")?)?;
            let timed_out = reason == "running" && tokio::time::Instant::now() >= deadline;
            if reason == "running" && !timed_out && !timeout.is_zero() {
                continue;
            }
            result["wait"] = json!({"terminal":terminal,"timedOut":timed_out && !timeout.is_zero(),"reason":reason});
            return Ok(result);
        }
        tokio::time::sleep_until(
            deadline.min(tokio::time::Instant::now() + Duration::from_millis(100)),
        )
        .await;
    }
}

fn classify(status: &str) -> Result<(bool, &'static str), String> {
    match status {
        "completed" | "failed" | "stopped" | "interrupted" => Ok((true, "finished")),
        "prepared" => Ok((false, "not-started")),
        "paused" => Ok((false, "paused")),
        "running" => Ok((false, "running")),
        other => Err(format!("unrecognized workflow state: {other}")),
    }
}
