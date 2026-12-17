//! Shared, bounded run projection built from wf-store events and journal data.
use crate::{JournalEntry, RunDir, read_events, read_journal};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use wf_core::{
    ActivityKind, AgentEvent, AgentOutcome, ApprovalDecision, FailureKind, RunEvent, RunStatus,
    TokenUsage, ToolStatus,
};

pub const SUMMARY_TEXT_LIMIT: usize = 4096;
const DETAIL_TEXT_LIMIT: usize = 4096;
const DETAIL_MAX_ITEMS: usize = 32;
const TASK_ID_LIMIT: usize = 128;
const PHASE_TEXT_LIMIT: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskSummary {
    pub completed: usize,
    pub planned: Option<usize>,
    pub active: usize,
    pub failed: usize,
    pub skipped: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownUsage {
    pub known_tokens: u64,
    pub complete: bool,
    pub agents_with_unknown_usage: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSummary {
    pub run_id: String,
    pub status: String,
    pub phase: Option<String>,
    pub completed: usize,
    pub planned: Option<usize>,
    pub active: usize,
    pub failed: usize,
    pub skipped: usize,
    pub total_stable: bool,
    pub known_tokens: u64,
    pub usage: KnownUsage,
    pub tasks: TaskSummary,
    pub next_action: String,
    pub attempt: u32,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetailPage {
    pub cursor: String,
    pub next_cursor: String,
    pub items: Vec<Value>,
    pub total_events: usize,
    pub expired: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tally {
    Active,
    Completed,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AgentTally {
    state: Tally,
    phase: Option<String>,
    usage: TokenUsage,
    known: bool,
}

fn tally_for(outcome: &AgentOutcome) -> Tally {
    match outcome {
        AgentOutcome::Completed { .. } => Tally::Completed,
        AgentOutcome::Failed { .. } => Tally::Failed,
        AgentOutcome::Stopped => Tally::Skipped,
    }
}

fn truncate_utf8(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    if limit <= 3 {
        return text[..text.floor_char_boundary(limit)].to_owned();
    }
    let mut end = text.floor_char_boundary(limit - 3);
    while !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    format!("{}...", &text[..end])
}

fn task_item(mut value: Value, id: &str) -> Value {
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "taskId".into(),
            Value::String(truncate_utf8(id, TASK_ID_LIMIT)),
        );
    }
    value
}

fn outcome_state(outcome: &AgentOutcome) -> &'static str {
    match outcome {
        AgentOutcome::Completed { .. } => "completed",
        AgentOutcome::Failed { .. } => "failed",
        AgentOutcome::Stopped => "stopped",
    }
}

fn run_status_state(status: &RunStatus) -> &'static str {
    match status {
        RunStatus::Completed => "completed",
        RunStatus::Failed { .. } => "failed",
        RunStatus::Stopped => "stopped",
        RunStatus::Interrupted => "interrupted",
    }
}

fn tool_state(status: ToolStatus) -> &'static str {
    match status {
        ToolStatus::InProgress => "tool_in_progress",
        ToolStatus::Completed => "tool_completed",
        ToolStatus::Failed => "tool_failed",
    }
}

fn activity_state(kind: ActivityKind, delta: bool) -> &'static str {
    match (delta, kind) {
        (false, ActivityKind::Message) => "activity_message",
        (false, ActivityKind::Reasoning) => "activity_reasoning",
        (false, ActivityKind::Plan) => "activity_plan",
        (true, ActivityKind::Message) => "delta_message",
        (true, ActivityKind::Reasoning) => "delta_reasoning",
        (true, ActivityKind::Plan) => "delta_plan",
    }
}

fn failure_state(kind: &FailureKind) -> (&'static str, Option<u64>) {
    match kind {
        FailureKind::Generic => ("generic", None),
        FailureKind::Budget => ("budget", None),
        FailureKind::RateLimit { retry_after_ms } => ("rate_limit", *retry_after_ms),
        FailureKind::QuotaExhausted => ("quota_exhausted", None),
        FailureKind::UsageLimit { reset_utc_ms } => ("usage_limit", Some(*reset_utc_ms)),
        FailureKind::Authentication => ("authentication", None),
        FailureKind::BalanceExhausted => ("balance_exhausted", None),
        FailureKind::SandboxDenied => ("sandbox_denied", None),
        FailureKind::Timeout => ("timeout", None),
        FailureKind::SchemaInvalid => ("schema_invalid", None),
    }
}

fn tokens_value(usage: TokenUsage) -> Value {
    json!({
        "input": usage.input,
        "output": usage.output,
        "total": usage.gross_total(),
    })
}

#[allow(clippy::too_many_lines)] // Keep the exhaustive public-field allowlist together for privacy review.
fn project_event(event: &RunEvent) -> Value {
    match event {
        RunEvent::Paused { paused } => json!({
            "type": "paused",
            "state": if *paused { "paused" } else { "running" },
        }),
        RunEvent::RunStarted { phases, .. } => json!({
            "type": "run_started",
            "state": "started",
            "phaseCount": phases.len(),
        }),
        RunEvent::Phase { title } => json!({
            "type": "phase",
            "state": "changed",
            "bytes": title.len(),
        }),
        RunEvent::AgentStarted { id, attempt, .. } => task_item(
            json!({
                "type": "agent_started",
                "state": "active",
                "attempt": attempt,
            }),
            id,
        ),
        RunEvent::AgentUpdate { id, event } => {
            let detail = match event {
                AgentEvent::Started { .. } => json!({"state": "started"}),
                AgentEvent::ToolCall { status, .. } => json!({"state": tool_state(*status)}),
                AgentEvent::Activity {
                    kind,
                    text,
                    truncated,
                } => json!({
                    "state": activity_state(*kind, false),
                    "bytes": text.len(),
                    "truncated": truncated,
                }),
                AgentEvent::ActivityDelta { kind, delta, .. } => json!({
                    "state": activity_state(*kind, true),
                    "bytes": delta.len(),
                }),
                AgentEvent::UsageUpdate { usage } => json!({
                    "state": "usage_update",
                    "tokens": tokens_value(*usage),
                }),
                AgentEvent::Tokens { usage } => json!({
                    "state": "tokens",
                    "tokens": tokens_value(*usage),
                }),
                AgentEvent::Diagnostic { message } => json!({
                    "state": "diagnostic",
                    "bytes": message.len(),
                }),
                AgentEvent::Heartbeat => json!({"state": "heartbeat"}),
                AgentEvent::Configured { .. } => json!({"state": "configured"}),
                AgentEvent::ApprovalWait { pending } => json!({
                    "state": if *pending { "approval_wait" } else { "approval_clear" },
                }),
            };
            let mut item = detail;
            if let Some(object) = item.as_object_mut() {
                object.insert("type".into(), Value::String("agent_update".into()));
            }
            task_item(item, id)
        }
        RunEvent::AgentFinished { id, outcome } => {
            let mut item = json!({
                "type": "agent_finished",
                "state": outcome_state(outcome),
            });
            if let AgentOutcome::Failed {
                retryable, kind, ..
            } = outcome
                && let Some(object) = item.as_object_mut()
            {
                object.insert("retryable".into(), Value::Bool(*retryable));
                let (failure, retry_after) = failure_state(kind);
                object.insert("failure".into(), Value::String(failure.into()));
                if let Some(retry_after) = retry_after {
                    object.insert("retryAfterMs".into(), json!(retry_after));
                }
            }
            task_item(item, id)
        }
        RunEvent::AgentReused { id, outcome, .. } => task_item(
            json!({
                "type": "agent_reused",
                "state": outcome_state(outcome),
            }),
            id,
        ),
        RunEvent::ChildStarted { id, depth, .. } => task_item(
            json!({
                "type": "child_started",
                "state": "started",
                "depth": depth,
            }),
            id,
        ),
        RunEvent::ChildFinished {
            id, depth, status, ..
        } => task_item(
            json!({
                "type": "child_finished",
                "state": run_status_state(status),
                "depth": depth,
            }),
            id,
        ),
        RunEvent::Retry { id, attempt, .. } => task_item(
            json!({
                "type": "retry",
                "state": "retrying",
                "attempt": attempt,
            }),
            id,
        ),
        RunEvent::Log { message } => json!({
            "type": "log",
            "state": "logged",
            "bytes": message.len(),
        }),
        RunEvent::Limit { message } => json!({
            "type": "limit",
            "state": "limited",
            "bytes": message.len(),
        }),
        RunEvent::ApprovalRequested {
            agent_id,
            expires_in_secs,
            allow_for_agent,
            ..
        } => task_item(
            json!({
                "type": "approval_requested",
                "state": "requested",
                "expiresInSecs": expires_in_secs,
                "allowForAgent": allow_for_agent,
            }),
            agent_id,
        ),
        RunEvent::ApprovalResolved {
            agent_id, decision, ..
        } => task_item(
            json!({
                "type": "approval_resolved",
                "state": match decision {
                    ApprovalDecision::ApproveOnce => "approve_once",
                    ApprovalDecision::ApproveForAgent => "approve_for_agent",
                    ApprovalDecision::Deny { .. } => "deny",
                },
            }),
            agent_id,
        ),
        RunEvent::RunFinished { status, result } => json!({
            "type": "run_finished",
            "state": run_status_state(status),
            "hasResult": result.is_some(),
        }),
    }
}

fn serialized_page_len(page: &DetailPage) -> Result<usize, String> {
    serde_json::to_vec(page)
        .map(|bytes| bytes.len())
        .map_err(|error| error.to_string())
}

struct Projection {
    agents: BTreeMap<String, AgentTally>,
    previous_usage: TokenUsage,
    previous_unknown: usize,
    current_phase: Option<String>,
    attempt: u32,
}
fn collect_events(dir: &RunDir) -> Result<Projection, String> {
    let events = read_events(dir).map_err(|error| error.to_string())?;
    let mut agents: BTreeMap<String, AgentTally> = BTreeMap::new();
    let mut previous_usage = TokenUsage::default();
    let mut previous_unknown = 0usize;
    let mut current_phase: Option<String> = None;
    let mut attempt = 1u32;
    let mut seen_run_start = false;

    for event in &events {
        match event {
            RunEvent::RunStarted { .. } => {
                if seen_run_start {
                    attempt = attempt.saturating_add(1);
                }
                seen_run_start = true;
                if !agents.is_empty() {
                    for agent in agents.values() {
                        previous_usage.accumulate(agent.usage);
                        if !agent.known {
                            previous_unknown = previous_unknown.saturating_add(1);
                        }
                    }
                    agents.clear();
                }
                current_phase = None;
            }
            RunEvent::Phase { title } => current_phase = Some(title.clone()),
            RunEvent::AgentStarted { id, spec, .. } => {
                let phase = spec.phase.clone().or_else(|| current_phase.clone());
                if let Some(agent) = agents.get_mut(id) {
                    agent.state = Tally::Active;
                    agent.phase = phase;
                } else {
                    agents.insert(
                        id.clone(),
                        AgentTally {
                            state: Tally::Active,
                            phase,
                            usage: TokenUsage::default(),
                            known: false,
                        },
                    );
                }
            }
            RunEvent::AgentUpdate { id, event } => {
                if let AgentEvent::Tokens { usage } = event
                    && let Some(agent) = agents.get_mut(id)
                {
                    agent.usage.accumulate(*usage);
                    agent.known = true;
                }
            }
            RunEvent::AgentFinished { id, outcome } => {
                if let Some(agent) = agents.get_mut(id) {
                    agent.state = tally_for(outcome);
                }
            }
            RunEvent::AgentReused { id, outcome, .. } => {
                agents.insert(
                    id.clone(),
                    AgentTally {
                        state: tally_for(outcome),
                        phase: current_phase.clone(),
                        usage: TokenUsage::default(),
                        known: true,
                    },
                );
            }
            RunEvent::Retry { id, .. } => {
                if let Some(agent) = agents.get_mut(id) {
                    agent.state = Tally::Active;
                }
            }
            _ => {}
        }
    }

    Ok(Projection {
        agents,
        previous_usage,
        previous_unknown,
        current_phase,
        attempt,
    })
}
fn fill_usage(dir: &RunDir, agents: &mut BTreeMap<String, AgentTally>) -> Result<(), String> {
    let journal_path = dir.journal_path();
    if agents.values().any(|agent| !agent.known) && journal_path.is_file() {
        let entries = read_journal(&journal_path).map_err(|error| error.to_string())?;
        for entry in entries {
            if let JournalEntry::AgentFinished {
                agent_id,
                tokens,
                usage,
                ..
            } = entry
                && let Some(agent) = agents.get_mut(&agent_id)
                && !agent.known
                && (usage.is_some() || tokens > 0)
            {
                agent.usage = usage.unwrap_or_else(|| TokenUsage::from_counts(tokens, 0));
                agent.known = true;
            }
        }
    }

    Ok(())
}
/// Project the durable state/events/journal of a run into one bounded summary.
///
/// # Errors
/// Reports corrupt complete event or journal records and run identifier failures.
pub fn build(dir: &RunDir, status: &str) -> Result<RunSummary, String> {
    let Projection {
        mut agents,
        previous_usage,
        previous_unknown,
        current_phase,
        attempt,
    } = collect_events(dir)?;
    fill_usage(dir, &mut agents)?;
    let mut completed = 0usize;
    let mut active = 0usize;
    let mut failed = 0usize;
    let mut skipped = 0usize;
    let mut unknown = previous_unknown;
    let mut usage = previous_usage;
    let mut seen_phase = None;
    for agent in agents.values() {
        match agent.state {
            Tally::Active => active = active.saturating_add(1),
            Tally::Completed => completed = completed.saturating_add(1),
            Tally::Failed => failed = failed.saturating_add(1),
            Tally::Skipped => skipped = skipped.saturating_add(1),
        }
        usage.accumulate(agent.usage);
        if !agent.known {
            unknown = unknown.saturating_add(1);
        }
        if seen_phase.is_none()
            && agent.state == Tally::Active
            && let Some(phase) = &agent.phase
        {
            seen_phase = Some(phase.clone());
        }
    }
    let phase = current_phase
        .or(seen_phase)
        .map(|phase| truncate_utf8(&phase, PHASE_TEXT_LIMIT));
    let total = agents.len();
    let planned = Some(total);
    let total_stable = matches!(status, "completed" | "failed" | "stopped" | "interrupted");
    let known_tokens = usage.gross_total();
    let usage_complete = unknown == 0;
    let next_action = next_action(status, active, failed).to_owned();
    let run_id = dir
        .path()
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or_default()
        .to_owned();
    let phase_text = phase.as_deref().unwrap_or("no phase");
    let counter_line = if total_stable {
        format!(
            "Tasks: {completed}/{total} completed, {failed} failed, {skipped} skipped, {active} active"
        )
    } else {
        format!(
            "Tasks: {completed} completed, {active} active, {failed} failed, {skipped} skipped (total may change)"
        )
    };
    let usage_line = if usage_complete {
        format!("Known usage: {known_tokens} tokens")
    } else {
        format!("Known usage: {known_tokens} tokens (lower bound; {unknown} agents without usage)")
    };
    let text = truncate_utf8(
        &format!(
            "Workflow {run_id}: {status} · phase {phase_text}\n{counter_line}\n{usage_line}\nNext: {next_action}"
        ),
        SUMMARY_TEXT_LIMIT,
    );
    Ok(RunSummary {
        run_id,
        status: status.to_owned(),
        phase,
        completed,
        planned,
        active,
        failed,
        skipped,
        total_stable,
        known_tokens,
        usage: KnownUsage {
            known_tokens,
            complete: usage_complete,
            agents_with_unknown_usage: unknown,
        },
        tasks: TaskSummary {
            completed,
            planned,
            active,
            failed,
            skipped,
        },
        next_action,
        attempt,
        text,
    })
}

fn next_action(status: &str, active: usize, failed: usize) -> &'static str {
    match status {
        "prepared" => "Start or wait for the runner; no agents are active yet.",
        "running" if active > 0 => {
            "Wait for active agents or use workflow_control to pause or stop."
        }
        "running" => {
            "Wait for completion with workflow_wait or inspect progress with workflow_status."
        }
        "paused" => "Use workflow_control with continue to resume or stop to cancel.",
        "completed" => "Read the result with workflow_result.",
        "failed" if failed > 0 => {
            "Inspect failures with workflow_result and resume after repairing the cause."
        }
        "failed" => "Inspect the failure with workflow_result.",
        "stopped" => "Resume the workflow or start a new run if the work is still needed.",
        "interrupted" => "Resume the interrupted workflow to continue from the journal.",
        _ => "Inspect status with workflow_status.",
    }
}

#[must_use]
pub fn cursor_at(index: usize) -> String {
    format!("v1:{index}")
}

/// Cursor immediately after the last durable event of the run.
///
/// # Errors
/// Reports corrupt complete event records.
pub fn current_cursor(dir: &RunDir) -> Result<String, String> {
    let events = read_events(dir).map_err(|error| error.to_string())?;
    Ok(cursor_at(events.len()))
}

fn parse_cursor(cursor: Option<&str>) -> Result<usize, String> {
    let Some(cursor) = cursor.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(0);
    };
    let raw = cursor.strip_prefix("v1:").unwrap_or(cursor);
    raw.parse::<usize>()
        .map_err(|_| "invalid cursor: expected the value returned by workflow_status".to_owned())
}

/// Return one bounded page of event detail after the supplied opaque cursor.
///
/// # Errors
/// Reports invalid cursors and corrupt complete event records.
pub fn detail_page(dir: &RunDir, cursor: Option<&str>) -> Result<DetailPage, String> {
    let events = read_events(dir).map_err(|error| error.to_string())?;
    let mut start = parse_cursor(cursor)?;
    let mut expired = false;
    if start > events.len() {
        start = 0;
        expired = true;
    }
    let total_events = events.len();
    let mut items = Vec::new();
    let mut index = start;
    while index < total_events && items.len() < DETAIL_MAX_ITEMS {
        let mut item = project_event(&events[index]);
        if let Some(object) = item.as_object_mut() {
            object.insert("index".into(), json!(index));
        }
        items.push(item);
        let next_index = index.saturating_add(1);
        let candidate_cursor = cursor_at(next_index);
        let candidate = DetailPage {
            cursor: candidate_cursor.clone(),
            next_cursor: candidate_cursor,
            items: items.clone(),
            total_events,
            expired,
        };
        if serialized_page_len(&candidate)? <= DETAIL_TEXT_LIMIT {
            index = next_index;
            continue;
        }
        items.pop();
        if items.is_empty() {
            items.push(json!({
                "index": index,
                "type": "truncated",
                "truncated": true,
            }));
            let fallback_cursor = cursor_at(next_index);
            let fallback = DetailPage {
                cursor: fallback_cursor.clone(),
                next_cursor: fallback_cursor,
                items: items.clone(),
                total_events,
                expired,
            };
            if serialized_page_len(&fallback)? > DETAIL_TEXT_LIMIT {
                return Err("detail page metadata exceeds the size limit".into());
            }
            index = next_index;
        }
        break;
    }
    let next_cursor = cursor_at(index);
    Ok(DetailPage {
        cursor: next_cursor.clone(),
        next_cursor,
        items,
        total_events,
        expired,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::too_many_lines)] // Disposable fixtures and focused assertions only.
mod tests {
    use super::{
        DETAIL_MAX_ITEMS, SUMMARY_TEXT_LIMIT, build, current_cursor, cursor_at, detail_page,
    };
    use crate::{Journal, JournalEntry, RunDir, append_event};
    use serde_json::{Value, json};
    use std::path::PathBuf;
    use tempfile::tempdir;
    use wf_core::{
        ActivityKind, AgentEvent, AgentOutcome, AgentSpec, FailureKind, ModelDefaults, RunEvent,
        RunStatus, TokenUsage, ToolDetail, ToolStatus, WorktreeInfo,
    };

    fn agent_started(id: &str, mut spec: AgentSpec, attempt: u32) -> RunEvent {
        let key = wf_core::agent_key(&spec, 0);
        spec.agent_id = Some(id.into());
        RunEvent::AgentStarted {
            id: id.into(),
            key,
            spec: Box::new(spec),
            attempt,
            defaults: None,
        }
    }

    fn completed(text: &str) -> AgentOutcome {
        AgentOutcome::Completed {
            text: text.into(),
            value: None,
            worktree: None,
        }
    }

    fn cursor_index(cursor: &str) -> usize {
        cursor.strip_prefix("v1:").unwrap().parse().unwrap()
    }

    fn write_events_fast(dir: &RunDir, events: &[RunEvent]) {
        let mut text = String::new();
        for event in events {
            text.push_str(&serde_json::to_string(event).unwrap());
            text.push('\n');
        }
        std::fs::write(dir.events_path(), text).unwrap();
    }

    #[test]
    fn detail_page_redacts_canaries_and_bounds_escaped_json() {
        let root = tempdir().unwrap();
        let dir = RunDir::create(root.path(), "redaction").unwrap();
        let canary = "SYNTHETIC_CANARY_M15_7f3a";
        let giant = "界".repeat(5000);
        let mut secret_spec = AgentSpec::new(format!("{canary} prompt {giant}"));
        secret_spec.phase = Some(format!("{canary} phase"));
        secret_spec.model = Some(canary.into());
        secret_spec.schema = Some(json!({"secret": canary, "huge": giant}));
        let key = wf_core::agent_key(&secret_spec, 0);
        let mut reused_key = AgentSpec::new("reuse");
        reused_key.agent_id = Some("agent-3".into());
        let reused_key = wf_core::agent_key(&reused_key, 0);
        let events = vec![
            RunEvent::RunStarted {
                run_id: "redaction".into(),
                name: canary.into(),
                phases: vec![canary.into(), giant.clone()],
            },
            RunEvent::Phase {
                title: format!("{canary} {giant}"),
            },
            RunEvent::AgentStarted {
                id: "agent-1".into(),
                key,
                spec: Box::new(secret_spec),
                attempt: 1,
                defaults: None,
            },
            RunEvent::AgentUpdate {
                id: "agent-1".into(),
                event: AgentEvent::Started {
                    session_id: Some(canary.into()),
                    effective_model: Some(canary.into()),
                    effective_effort: Some(canary.into()),
                },
            },
            RunEvent::AgentUpdate {
                id: "agent-1".into(),
                event: AgentEvent::ToolCall {
                    name: canary.into(),
                    status: ToolStatus::Completed,
                    detail: Some(ToolDetail {
                        exit_code: Some(9),
                        output_tail: Some(format!("{canary} {giant}")),
                        files: vec![format!("C:\\secret\\{canary}")],
                        truncated: true,
                    }),
                },
            },
            RunEvent::AgentUpdate {
                id: "agent-1".into(),
                event: AgentEvent::Activity {
                    kind: ActivityKind::Message,
                    text: format!("{canary} {giant}"),
                    truncated: false,
                },
            },
            RunEvent::AgentUpdate {
                id: "agent-1".into(),
                event: AgentEvent::ActivityDelta {
                    kind: ActivityKind::Reasoning,
                    item_id: canary.into(),
                    delta: format!("{canary} {giant}"),
                },
            },
            RunEvent::AgentUpdate {
                id: "agent-1".into(),
                event: AgentEvent::Diagnostic {
                    message: format!("{canary} {giant}"),
                },
            },
            RunEvent::AgentUpdate {
                id: "agent-1".into(),
                event: AgentEvent::Tokens {
                    usage: TokenUsage::from_counts(7, 3),
                },
            },
            RunEvent::AgentUpdate {
                id: "agent-1".into(),
                event: AgentEvent::Configured {
                    overrides: ModelDefaults {
                        model: Some(canary.into()),
                        effort: Some(canary.into()),
                    },
                },
            },
            RunEvent::AgentUpdate {
                id: "agent-1".into(),
                event: AgentEvent::ApprovalWait { pending: true },
            },
            RunEvent::AgentUpdate {
                id: "agent-1".into(),
                event: AgentEvent::Heartbeat,
            },
            RunEvent::AgentFinished {
                id: "agent-1".into(),
                outcome: AgentOutcome::Completed {
                    text: format!("{canary} {giant}"),
                    value: Some(json!({"result": canary, "path": "C:\\secret\\x"})),
                    worktree: Some(WorktreeInfo {
                        base_commit: Some(canary.into()),
                        path: PathBuf::from(format!("C:\\secret\\{canary}")),
                        branch: canary.into(),
                        changed: true,
                        snapshot: Some(canary.into()),
                    }),
                },
            },
            RunEvent::AgentFinished {
                id: "agent-2".into(),
                outcome: AgentOutcome::Failed {
                    reason: canary.into(),
                    retryable: true,
                    kind: FailureKind::RateLimit {
                        retry_after_ms: Some(25),
                    },
                },
            },
            RunEvent::AgentReused {
                id: "agent-3".into(),
                key: reused_key,
                outcome: completed(&format!("{canary} reuse")),
            },
            RunEvent::Retry {
                id: "agent-1".into(),
                attempt: 2,
                reason: canary.into(),
            },
            RunEvent::ChildStarted {
                id: "child-1".into(),
                parent_child_id: Some(canary.into()),
                name: canary.into(),
                depth: 2,
            },
            RunEvent::ChildFinished {
                id: "child-1".into(),
                parent_child_id: Some(canary.into()),
                name: canary.into(),
                depth: 2,
                status: RunStatus::Failed {
                    message: canary.into(),
                },
            },
            RunEvent::Log {
                message: format!("{canary} {giant}"),
            },
            RunEvent::Limit {
                message: format!("{canary} {giant}"),
            },
            RunEvent::ApprovalRequested {
                request_id: canary.into(),
                agent_id: "agent-1".into(),
                kind: canary.into(),
                summary: canary.into(),
                expires_in_secs: 30,
                allow_for_agent: true,
            },
            RunEvent::ApprovalResolved {
                request_id: canary.into(),
                agent_id: "agent-1".into(),
                decision: wf_core::ApprovalDecision::Deny {
                    reason: Some(canary.into()),
                },
            },
            RunEvent::RunFinished {
                status: RunStatus::Failed {
                    message: canary.into(),
                },
                result: Some(json!({"result": canary, "content": giant})),
            },
        ];
        for event in &events {
            append_event(&dir, event).unwrap();
        }
        let mut cursor = None;
        let mut seen = 0usize;
        loop {
            let page = detail_page(&dir, cursor.as_deref()).unwrap();
            let encoded = serde_json::to_string(&page).unwrap();
            assert!(encoded.len() <= SUMMARY_TEXT_LIMIT, "{}", encoded.len());
            assert!(!encoded.contains(canary), "{encoded}");
            assert!(!encoded.contains('界'), "{encoded}");
            for item in &page.items {
                let object = item.as_object().unwrap();
                assert!(object.get("index").is_some_and(Value::is_u64));
                assert!(object.get("type").is_some_and(Value::is_string));
                for key in object.keys() {
                    assert!(
                        matches!(
                            key.as_str(),
                            "index"
                                | "type"
                                | "taskId"
                                | "state"
                                | "attempt"
                                | "depth"
                                | "phaseCount"
                                | "bytes"
                                | "truncated"
                                | "tokens"
                                | "failure"
                                | "retryable"
                                | "retryAfterMs"
                                | "expiresInSecs"
                                | "allowForAgent"
                                | "hasResult"
                        ),
                        "unexpected detail key: {key}"
                    );
                }
                if let Some(tokens) = object.get("tokens") {
                    assert!(tokens.is_object());
                }
            }
            seen += page.items.len();
            if seen == events.len() {
                assert_eq!(page.next_cursor, current_cursor(&dir).unwrap());
                break;
            }
            assert_ne!(page.items, [] as [Value; 0]);
            let previous = cursor.clone();
            cursor = Some(page.next_cursor);
            assert_ne!(Some(cursor.clone().unwrap()), previous);
        }
        assert_eq!(seen, events.len());
    }

    #[test]
    fn detail_page_bounds_giant_escaped_task_ids() {
        let root = tempdir().unwrap();
        let dir = RunDir::create(root.path(), "escaped").unwrap();
        let giant_id = format!("{}\n\"\\\u{1}", "界".repeat(600));
        let mut events = vec![];
        for index in 0..80u32 {
            events.push(RunEvent::Retry {
                id: format!("{index}-{giant_id}"),
                attempt: index + 1,
                reason: "secret".into(),
            });
        }
        write_events_fast(&dir, &events);
        let mut cursor = None;
        let mut next_index = 0usize;
        let mut pages = 0usize;
        while next_index < events.len() {
            let page = detail_page(&dir, cursor.as_deref()).unwrap();
            let encoded = serde_json::to_string(&page).unwrap();
            assert!(encoded.len() <= SUMMARY_TEXT_LIMIT, "{}", encoded.len());
            assert_ne!(page.items, [] as [Value; 0]);
            assert!(page.items.len() <= DETAIL_MAX_ITEMS);
            for item in &page.items {
                assert_eq!(
                    usize::try_from(item["index"].as_u64().unwrap()).unwrap(),
                    next_index
                );
                assert!(item["taskId"].as_str().unwrap().len() <= 128);
                next_index += 1;
            }
            let previous = cursor.as_deref().map_or(0, cursor_index);
            assert!(cursor_index(&page.next_cursor) > previous);
            cursor = Some(page.next_cursor);
            pages += 1;
            assert!(pages < 1000);
        }
        assert_eq!(next_index, events.len());
        assert_eq!(cursor.unwrap(), current_cursor(&dir).unwrap());
    }

    #[test]
    fn detail_page_paginates_ten_thousand_events_and_expired_cursor_restarts() {
        let root = tempdir().unwrap();
        let dir = RunDir::create(root.path(), "many").unwrap();
        let events: Vec<_> = (0..10_000)
            .map(|index| RunEvent::Log {
                message: format!("event {index}"),
            })
            .collect();
        write_events_fast(&dir, &events);
        let mut cursor = None;
        let mut expected_index = 0usize;
        for _ in 0..4 {
            let page = detail_page(&dir, cursor.as_deref()).unwrap();
            assert!(serde_json::to_string(&page).unwrap().len() <= SUMMARY_TEXT_LIMIT);
            assert_eq!(page.total_events, 10_000);
            assert_ne!(page.items, [] as [Value; 0]);
            for item in &page.items {
                assert_eq!(
                    usize::try_from(item["index"].as_u64().unwrap()).unwrap(),
                    expected_index
                );
                expected_index += 1;
            }
            assert_eq!(page.next_cursor, cursor_at(expected_index));
            cursor = Some(page.next_cursor);
        }
        assert!(expected_index > 0);
        let tail = detail_page(&dir, Some(&cursor_at(9_990))).unwrap();
        assert!(!tail.expired);
        assert_eq!(tail.items.len(), 10);
        assert_eq!(tail.items[0]["index"], 9_990);
        assert_eq!(tail.next_cursor, cursor_at(10_000));

        let expired = detail_page(&dir, Some(&cursor_at(10_001))).unwrap();
        assert!(expired.expired);
        assert_eq!(expired.total_events, 10_000);
        assert_eq!(expired.items[0]["index"], 0);
        assert!(cursor_index(&expired.next_cursor) > 0);
        assert_ne!(expired.items, [] as [Value; 0]);
        assert!(detail_page(&dir, Some("not-a-cursor")).is_err());
    }

    #[test]
    fn summary_counts_empty_attempts_retry_usage_and_bounds_phase() {
        let root = tempdir().unwrap();
        let dir = RunDir::create(root.path(), "attempts").unwrap();
        let giant_phase = "界".repeat(5000);
        for event in [
            RunEvent::RunStarted {
                run_id: "attempts".into(),
                name: "first".into(),
                phases: vec![],
            },
            RunEvent::RunStarted {
                run_id: "attempts".into(),
                name: "empty".into(),
                phases: vec![],
            },
            RunEvent::RunStarted {
                run_id: "attempts".into(),
                name: "third".into(),
                phases: vec![],
            },
            RunEvent::Phase {
                title: giant_phase.clone(),
            },
            agent_started("agent-1", AgentSpec::new("work"), 1),
            RunEvent::AgentUpdate {
                id: "agent-1".into(),
                event: AgentEvent::Tokens {
                    usage: TokenUsage::from_counts(4, 1),
                },
            },
            RunEvent::AgentFinished {
                id: "agent-1".into(),
                outcome: AgentOutcome::Failed {
                    reason: "transient".into(),
                    retryable: true,
                    kind: FailureKind::Generic,
                },
            },
            RunEvent::Retry {
                id: "agent-1".into(),
                attempt: 2,
                reason: "transient".into(),
            },
        ] {
            append_event(&dir, &event).unwrap();
        }
        let after_retry = build(&dir, "running").unwrap();
        assert_eq!(after_retry.attempt, 3);
        assert_eq!(after_retry.active, 1);
        assert_eq!(after_retry.failed, 0);
        assert_eq!(after_retry.completed, 0);
        assert_eq!(after_retry.known_tokens, 5);
        assert!(after_retry.usage.complete);
        assert!(after_retry.phase.as_deref().unwrap().starts_with('界'));
        assert!(after_retry.phase.as_deref().unwrap().len() <= 1024);

        for event in [
            agent_started("agent-1", AgentSpec::new("work"), 2),
            RunEvent::AgentUpdate {
                id: "agent-1".into(),
                event: AgentEvent::Tokens {
                    usage: TokenUsage::from_counts(10, 5),
                },
            },
            RunEvent::AgentFinished {
                id: "agent-1".into(),
                outcome: completed("done"),
            },
        ] {
            append_event(&dir, &event).unwrap();
        }
        let summary = build(&dir, "completed").unwrap();
        assert_eq!(summary.attempt, 3);
        assert_eq!(summary.completed, 1);
        assert_eq!(summary.active, 0);
        assert_eq!(summary.failed, 0);
        assert_eq!(summary.known_tokens, 20);
        assert_eq!(summary.usage.known_tokens, 20);
        assert!(summary.usage.complete);
        assert_eq!(summary.usage.agents_with_unknown_usage, 0);
        assert!(summary.text.len() <= SUMMARY_TEXT_LIMIT);
        assert!(summary.text.contains("Tasks: 1/1 completed"));
        assert!(summary.text.contains("Known usage: 20 tokens"));
        assert!(summary.text.contains("Next:"));
        assert!(summary.phase.as_deref().unwrap().len() <= 1024);
    }

    #[test]
    fn summary_counts_unknown_usage_and_skips_unneeded_journal() {
        let root = tempdir().unwrap();
        let known = RunDir::create(root.path(), "known").unwrap();
        for event in [
            agent_started("agent-1", AgentSpec::new("known"), 1),
            RunEvent::AgentUpdate {
                id: "agent-1".into(),
                event: AgentEvent::Tokens {
                    usage: TokenUsage::from_counts(12, 3),
                },
            },
            RunEvent::AgentFinished {
                id: "agent-1".into(),
                outcome: completed("done"),
            },
        ] {
            append_event(&known, &event).unwrap();
        }
        std::fs::write(known.journal_path(), b"not a valid journal line\n").unwrap();
        let summary = build(&known, "completed").unwrap();
        assert_eq!(summary.known_tokens, 15);
        assert!(summary.usage.complete);
        assert_eq!(summary.usage.agents_with_unknown_usage, 0);

        let unknown = RunDir::create(root.path(), "unknown").unwrap();
        for event in [
            RunEvent::RunStarted {
                run_id: "unknown".into(),
                name: "unknown".into(),
                phases: vec![],
            },
            agent_started("agent-1", AgentSpec::new("finished without usage"), 1),
            RunEvent::AgentFinished {
                id: "agent-1".into(),
                outcome: completed("done"),
            },
            agent_started("agent-2", AgentSpec::new("active without usage"), 1),
        ] {
            append_event(&unknown, &event).unwrap();
        }
        let summary = build(&unknown, "running").unwrap();
        assert_eq!(summary.known_tokens, 0);
        assert!(!summary.usage.complete);
        assert_eq!(summary.usage.agents_with_unknown_usage, 2);
        assert_eq!(summary.completed, 1);
        assert_eq!(summary.active, 1);
        assert!(summary.text.contains("lower bound; 2 agents without usage"));
        assert!(summary.text.len() <= SUMMARY_TEXT_LIMIT);

        let journal_backed = RunDir::create(root.path(), "journal").unwrap();
        for event in [
            agent_started("agent-1", AgentSpec::new("journal usage"), 1),
            RunEvent::AgentFinished {
                id: "agent-1".into(),
                outcome: completed("done"),
            },
        ] {
            append_event(&journal_backed, &event).unwrap();
        }
        let mut journal = Journal::open(journal_backed.journal_path()).unwrap();
        journal
            .append(&JournalEntry::AgentFinished {
                seq: 1,
                agent_id: "agent-1".into(),
                outcome: completed("done"),
                tokens: 42,
                usage: None,
            })
            .unwrap();
        let summary = build(&journal_backed, "completed").unwrap();
        assert_eq!(summary.known_tokens, 42);
        assert!(summary.usage.complete);
        assert_eq!(summary.usage.agents_with_unknown_usage, 0);
    }
}
