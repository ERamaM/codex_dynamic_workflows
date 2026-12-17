use crate::runner::{RunConfig, RunnerState};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};
use wf_core::{AgentOutcome, RunEvent, SandboxMode, TokenUsage};
use wf_store::{JournalEntry, RunDir};

struct RunEvidence {
    run_id: String,
    tasks: BTreeMap<String, Value>,
    models: BTreeMap<String, u64>,
    configured: Value,
    tokens: u64,
    usage: TokenUsage,
    changes: BTreeSet<String>,
    evidence: Value,
}

struct TaskScan {
    tasks: BTreeMap<String, Value>,
    tokens: u64,
    usage: TokenUsage,
    worktrees: BTreeSet<String>,
}

fn outcome_status(outcome: &AgentOutcome) -> &'static str {
    match outcome {
        AgentOutcome::Completed { .. } => "completed",
        AgentOutcome::Failed { .. } => "failed",
        AgentOutcome::Stopped => "stopped",
    }
}

fn sandbox_name(sandbox: SandboxMode) -> &'static str {
    match sandbox {
        SandboxMode::ReadOnly => "read-only",
        SandboxMode::WorkspaceWrite => "workspace-write",
    }
}

fn read_journal_optional(dir: &RunDir) -> Result<Vec<JournalEntry>, String> {
    let path = dir.journal_path();
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() && !wf_core::is_symlink_metadata(&metadata) => {
            wf_store::read_journal(&path).map_err(|error| error.to_string())
        }
        Ok(_) => Err("run journal is not a regular file".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(error) => Err(error.to_string()),
    }
}

struct EventSummary {
    specs: BTreeMap<String, Value>,
    outcomes: BTreeMap<String, String>,
    reused: BTreeSet<String>,
    models: BTreeMap<String, u64>,
}

fn summarize_events(events: &[RunEvent]) -> EventSummary {
    let mut summary = EventSummary {
        specs: BTreeMap::new(),
        outcomes: BTreeMap::new(),
        reused: BTreeSet::new(),
        models: BTreeMap::new(),
    };
    for event in events {
        match event {
            RunEvent::AgentStarted { id, spec, key, .. } => {
                let model = spec.model.clone().unwrap_or_else(|| "default".to_owned());
                *summary.models.entry(model.clone()).or_default() += 1;
                summary.specs.insert(
                    id.clone(),
                    json!({
                        "key": key.0,
                        "phase": spec.phase,
                        "model": model,
                        "effort": spec.effort,
                        "agentType": spec.agent_type,
                        "sandbox": sandbox_name(spec.sandbox),
                        "isolated": spec.isolation.is_some()
                    }),
                );
            }
            RunEvent::AgentFinished { id, outcome } => {
                summary
                    .outcomes
                    .insert(id.clone(), outcome_status(outcome).to_owned());
            }
            RunEvent::AgentReused { id, outcome, .. } => {
                summary
                    .outcomes
                    .insert(id.clone(), outcome_status(outcome).to_owned());
                summary.reused.insert(id.clone());
            }
            _ => {}
        }
    }
    summary
}

fn task_status(value: &mut Value, status: &str) {
    if let Some(object) = value.as_object_mut() {
        object.insert("status".into(), Value::String(status.to_owned()));
    }
}

fn apply_finished(
    tasks: &mut BTreeMap<String, Value>,
    id: &str,
    outcome: &AgentOutcome,
    tokens: u64,
    usage: Option<TokenUsage>,
    totals: &mut (u64, TokenUsage),
) {
    let task = tasks.entry(id.to_owned()).or_insert_with(|| {
        json!({
            "id": id,
            "status": outcome_status(outcome),
            "tokens": 0,
            "reused": false
        })
    });
    task_status(task, outcome_status(outcome));
    if let Some(object) = task.as_object_mut() {
        object.insert("tokens".into(), json!(tokens));
        if let Some(usage) = usage {
            object.insert("usage".into(), usage.breakdown());
            totals.1.accumulate(usage);
        }
        if let AgentOutcome::Completed { worktree, .. } = outcome
            && let Some(tree) = worktree
            && tree.changed
        {
            object.insert("worktreeChanged".into(), Value::Bool(true));
        }
    }
    totals.0 = totals.0.saturating_add(tokens);
}

fn collect_tasks(entries: &[JournalEntry], events: &EventSummary) -> TaskScan {
    let mut tasks = BTreeMap::new();
    let mut totals = (0_u64, TokenUsage::default());
    let mut worktrees = BTreeSet::new();
    for entry in entries {
        match entry {
            JournalEntry::AgentStarted {
                agent_id,
                key,
                sandbox,
                isolated,
                phase,
                ..
            } => {
                let spec = events.specs.get(agent_id);
                tasks.insert(
                    agent_id.clone(),
                    json!({
                        "id": agent_id,
                        "key": key.0,
                        "phase": phase,
                        "sandbox": sandbox_name(*sandbox),
                        "isolated": isolated,
                        "model": spec.and_then(|value| value["model"].as_str()),
                        "effort": spec.and_then(|value| value["effort"].as_str()),
                        "agentType": spec.and_then(|value| value["agentType"].as_str()),
                        "status": "started",
                        "tokens": 0,
                        "reused": events.reused.contains(agent_id)
                    }),
                );
            }
            JournalEntry::AgentFinished {
                agent_id,
                outcome,
                tokens,
                usage,
                ..
            } => {
                apply_finished(&mut tasks, agent_id, outcome, *tokens, *usage, &mut totals);
                if let AgentOutcome::Completed {
                    worktree: Some(tree),
                    ..
                } = outcome
                    && tree.changed
                {
                    worktrees.insert(format!("worktree:{}", tree.branch));
                }
            }
            _ => {}
        }
    }
    for (id, spec) in &events.specs {
        if !tasks.contains_key(id) {
            let mut task = spec.clone();
            if let Some(object) = task.as_object_mut() {
                object.insert("id".into(), Value::String(id.clone()));
                object.insert(
                    "status".into(),
                    Value::String(
                        events
                            .outcomes
                            .get(id)
                            .cloned()
                            .unwrap_or_else(|| "started".into()),
                    ),
                );
                object.insert("tokens".into(), json!(0));
                object.insert("reused".into(), Value::Bool(events.reused.contains(id)));
            }
            tasks.insert(id.clone(), task);
        }
    }
    TaskScan {
        tasks,
        tokens: totals.0,
        usage: totals.1,
        worktrees,
    }
}

fn checkpoint_changes(dir: &RunDir) -> Result<(BTreeSet<String>, Value), String> {
    let listed = wf_store::checkpoint::list(dir)?;
    let checkpoints = listed["checkpoints"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let ids: Vec<Value> = checkpoints
        .iter()
        .map(|checkpoint| checkpoint["checkpointId"].clone())
        .collect();
    let mut changes = BTreeSet::new();
    for checkpoint in &checkpoints {
        if let Some(files) = checkpoint["files"].as_array() {
            for file in files {
                if file["beforeHash"] != file["afterHash"]
                    && let Some(path) = file["path"].as_str()
                {
                    changes.insert(path.to_owned());
                }
            }
        }
    }
    Ok((changes, json!({"count": checkpoints.len(), "ids": ids})))
}

fn configured_models(config: &RunConfig) -> Value {
    let defaults = config
        .settings
        .as_ref()
        .map(|settings| settings.defaults.clone())
        .unwrap_or_default();
    json!({
        "model": defaults.model,
        "effort": defaults.effort,
        "maxConcurrent": config.max_concurrent
    })
}

fn provenance(dir: &RunDir) -> Value {
    let path = dir.path().join("provenance.json");
    fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null)
}

fn result_summary(dir: &RunDir) -> Result<(bool, Value, Value), String> {
    if !dir.result_path().is_file() {
        return Ok((false, Value::Null, Value::Null));
    }
    let value: Value = crate::runner::read_json(&dir.result_path())?;
    Ok((true, value["status"].clone(), value["revision"].clone()))
}

fn collect_run(dir: &RunDir) -> Result<RunEvidence, String> {
    let state: RunnerState = crate::runner::read_json(&dir.state_path())?;
    let config = RunConfig::load(dir)?;
    let script_sha = fs::read(dir.script_path())
        .map(|bytes| crate::commands::digest(&bytes))
        .map_err(|error| error.to_string())?;
    let entries = read_journal_optional(dir)?;
    let events = wf_store::read_events(dir).map_err(|error| error.to_string())?;
    let event_summary = summarize_events(&events);
    let scan = collect_tasks(&entries, &event_summary);
    let tasks = scan.tasks;
    let tokens = scan.tokens;
    let usage = scan.usage;
    let mut changes = scan.worktrees;
    let (checkpoint_changes, checkpoint_summary) = checkpoint_changes(dir)?;
    changes.extend(checkpoint_changes);
    let (result_present, result_status, result_revision) = result_summary(dir)?;
    let completed = tasks
        .values()
        .filter(|task| task["status"] == "completed")
        .count();
    let failed = tasks
        .values()
        .filter(|task| task["status"] == "failed")
        .count();
    let run_id = crate::commands::run_id(dir)?;
    let evidence = json!({
        "runId": run_id,
        "status": state.status,
        "scriptSha256": script_sha,
        "journalEntries": entries.len(),
        "eventCount": events.len(),
        "completedAgents": completed,
        "failedAgents": failed,
        "checkpoints": checkpoint_summary,
        "resultPresent": result_present,
        "resultStatus": result_status,
        "resultRevision": result_revision,
        "provenance": provenance(dir)
    });
    Ok(RunEvidence {
        run_id,
        tasks,
        models: event_summary.models,
        configured: configured_models(&config),
        tokens,
        usage,
        changes,
        evidence,
    })
}

fn cost_value(tokens: u64, usage: TokenUsage) -> Value {
    let known = usage.gross_total();
    json!({
        "tokens": tokens,
        "knownTokens": known,
        "unknownTokens": tokens.saturating_sub(known),
        "usage": usage.breakdown()
    })
}

fn signed_delta(first: u64, second: u64) -> i64 {
    if second >= first {
        i64::try_from(second - first).unwrap_or(i64::MAX)
    } else {
        -i64::try_from(first - second).unwrap_or(i64::MAX)
    }
}

fn task_arrays(first: &RunEvidence, second: &RunEvidence) -> Value {
    let common: Vec<&String> = first
        .tasks
        .keys()
        .filter(|id| second.tasks.contains_key(*id))
        .collect();
    let only_first: Vec<&String> = first
        .tasks
        .keys()
        .filter(|id| !second.tasks.contains_key(*id))
        .collect();
    let only_second: Vec<&String> = second
        .tasks
        .keys()
        .filter(|id| !first.tasks.contains_key(*id))
        .collect();
    let changed: Vec<&String> = common
        .iter()
        .copied()
        .filter(|id| first.tasks.get(*id) != second.tasks.get(*id))
        .collect();
    json!({
        "runId": first.tasks.values().cloned().collect::<Vec<_>>(),
        "otherRunId": second.tasks.values().cloned().collect::<Vec<_>>(),
        "common": common,
        "onlyInRunId": only_first,
        "onlyInOtherRunId": only_second,
        "changed": changed
    })
}

fn changes_arrays(first: &RunEvidence, second: &RunEvidence) -> Value {
    json!({
        "runId": first.changes.iter().collect::<Vec<_>>(),
        "otherRunId": second.changes.iter().collect::<Vec<_>>(),
        "common": first.changes.intersection(&second.changes).collect::<Vec<_>>(),
        "onlyInRunId": first.changes.difference(&second.changes).collect::<Vec<_>>(),
        "onlyInOtherRunId": second.changes.difference(&first.changes).collect::<Vec<_>>()
    })
}

pub(super) fn compare(first_dir: &RunDir, second_dir: &RunDir) -> Result<Value, String> {
    let first = collect_run(first_dir)?;
    let second = collect_run(second_dir)?;
    let tasks = task_arrays(&first, &second);
    let changes = changes_arrays(&first, &second);
    let models_same = first.models == second.models;
    Ok(json!({
        "runId": first.run_id,
        "otherRunId": second.run_id,
        "evidence": {
            "runId": first.evidence,
            "otherRunId": second.evidence
        },
        "tasks": tasks,
        "models": {
            "runId": first.models,
            "otherRunId": second.models,
            "configured": {
                "runId": first.configured,
                "otherRunId": second.configured
            },
            "same": models_same
        },
        "cost": {
            "runId": cost_value(first.tokens, first.usage),
            "otherRunId": cost_value(second.tokens, second.usage),
            "tokensDelta": signed_delta(first.tokens, second.tokens),
            "same": first.tokens == second.tokens
        },
        "changes": changes
    }))
}
