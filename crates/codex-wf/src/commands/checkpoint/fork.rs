use crate::runner::{RunConfig, RunnerState};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};
use wf_core::{AgentKey, AgentOutcome, RunEvent, SandboxMode};
use wf_store::{JournalEntry, RunDir};

const MAX_INPUT_BYTES: usize = 64 * 1024 * 1024;

struct Cleanup(Option<RunDir>);

impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some(dir) = &self.0 {
            let _ = fs::remove_dir_all(dir.path());
        }
    }
}

struct ReusableRecord {
    agent_id: String,
    started: JournalEntry,
    finished: JournalEntry,
    outcome: AgentOutcome,
    outcome_hash: String,
    tokens: u64,
    key: String,
}

fn checked_bytes(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    wf_store::refuse_links(path).map_err(|error| error.to_string())?;
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if wf_core::is_symlink_metadata(&metadata) || !metadata.is_file() {
        return Err(format!(
            "expected regular unlinked input: {}",
            path.display()
        ));
    }
    if metadata.len() > u64::try_from(limit).unwrap_or(u64::MAX) {
        return Err(format!("input exceeds limit: {}", path.display()));
    }
    fs::read(path).map_err(|error| error.to_string())
}

fn sanitized_inputs(source: &RunDir) -> Result<(String, RunConfig), String> {
    wf_store::refuse_links(source.path()).map_err(|error| error.to_string())?;
    for name in ["script.js", "run.json", "meta.json", "args.json"] {
        let path = source.path().join(name);
        if path.exists() {
            let _content = checked_bytes(&path, MAX_INPUT_BYTES)?;
        }
    }
    let script = String::from_utf8(checked_bytes(&source.script_path(), MAX_INPUT_BYTES)?)
        .map_err(|error| error.to_string())?;
    let mut config = RunConfig::load(source)?;
    config.rerun_agents.clear();
    config.rerun_override = wf_core::ModelDefaults::default();
    config.from_phase = None;
    config.invalidate_repo = false;
    config.owner = None;
    config.notification_session = None;
    Ok((script, config))
}

fn ancestor_hash(source: &RunDir, checkpoint: Option<&Value>) -> Result<String, String> {
    let mut bytes = Vec::new();
    let run_id = source
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("invalid source run directory")?;
    bytes.extend_from_slice(b"codex-wf-fork-ancestor-v1\0");
    bytes.extend_from_slice(run_id.as_bytes());
    bytes.push(0);
    for name in ["script.js", "meta.json", "args.json", "run.json"] {
        let path = source.path().join(name);
        let content = if path.exists() {
            checked_bytes(&path, MAX_INPUT_BYTES)?
        } else {
            Vec::new()
        };
        bytes.extend_from_slice(name.as_bytes());
        bytes.push(0);
        bytes.extend_from_slice(
            &u64::try_from(content.len())
                .unwrap_or(u64::MAX)
                .to_le_bytes(),
        );
        bytes.extend_from_slice(&content);
    }
    if let Some(checkpoint) = checkpoint {
        let encoded = serde_json::to_vec(checkpoint).map_err(|error| error.to_string())?;
        bytes.extend_from_slice(&encoded);
    }
    Ok(crate::commands::digest(&bytes))
}

fn select_checkpoint(source: &RunDir, id: Option<&str>) -> Result<Option<Value>, String> {
    let Some(id) = id else {
        return Ok(None);
    };
    let listed = wf_store::checkpoint::list(source)?;
    let checkpoints = listed["checkpoints"]
        .as_array()
        .ok_or("checkpoint list is malformed")?;
    let found = checkpoints
        .iter()
        .find(|checkpoint| checkpoint["checkpointId"].as_str() == Some(id))
        .cloned()
        .ok_or_else(|| format!("checkpoint not found: {id}"))?;
    Ok(Some(found))
}

fn read_source_journal(source: &RunDir) -> Result<Vec<JournalEntry>, String> {
    let path = source.journal_path();
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() && !wf_core::is_symlink_metadata(&metadata) => {
            wf_store::read_journal(&path).map_err(|error| error.to_string())
        }
        Ok(_) => Err("source journal is not a regular file".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(error) => Err(error.to_string()),
    }
}

fn completed_without_effects(outcome: &AgentOutcome) -> bool {
    match outcome {
        AgentOutcome::Completed { worktree, .. } => {
            worktree.as_ref().is_none_or(|tree| !tree.changed)
        }
        AgentOutcome::Failed { .. } | AgentOutcome::Stopped => false,
    }
}

fn collect_reusable(source: &RunDir, cursor: u64) -> Result<Vec<ReusableRecord>, String> {
    let entries = read_source_journal(source)?;
    let mut starts: BTreeMap<String, (AgentKey, SandboxMode, bool, Option<String>)> =
        BTreeMap::new();
    let mut records = Vec::new();
    for entry in entries {
        if entry.seq().is_some_and(|seq| seq > cursor) {
            break;
        }
        match entry {
            JournalEntry::HostRead { .. }
            | JournalEntry::RepoInvalidated { .. }
            | JournalEntry::ScriptRevision { .. } => {
                starts.clear();
                records.clear();
            }
            JournalEntry::AgentStarted {
                agent_id,
                key,
                sandbox,
                isolated,
                phase,
                ..
            } => {
                starts.insert(agent_id, (key, sandbox, isolated, phase));
            }
            JournalEntry::AgentFinished {
                agent_id,
                outcome,
                tokens,
                usage,
                ..
            } => {
                let Some((key, sandbox, isolated, phase)) = starts.remove(&agent_id) else {
                    continue;
                };
                if sandbox != SandboxMode::ReadOnly
                    || isolated
                    || !completed_without_effects(&outcome)
                {
                    continue;
                }
                let started = JournalEntry::AgentStarted {
                    seq: 0,
                    agent_id: agent_id.clone(),
                    key: key.clone(),
                    sandbox,
                    isolated,
                    phase,
                };
                let finished = JournalEntry::AgentFinished {
                    seq: 0,
                    agent_id: agent_id.clone(),
                    outcome: outcome.clone(),
                    tokens,
                    usage,
                };
                let encoded = serde_json::to_vec(&outcome).map_err(|error| error.to_string())?;
                records.push(ReusableRecord {
                    agent_id,
                    started,
                    finished,
                    outcome,
                    outcome_hash: crate::commands::digest(&encoded),
                    tokens,
                    key: key.0,
                });
            }
        }
    }
    Ok(records)
}

fn write_copied_records(new_dir: &RunDir, records: &[ReusableRecord]) -> Result<(), String> {
    let mut journal =
        wf_store::Journal::open(new_dir.journal_path()).map_err(|error| error.to_string())?;
    let mut seq = 0_u64;
    for record in records {
        let mut started = record.started.clone();
        if let JournalEntry::AgentStarted { seq: slot, .. } = &mut started {
            seq = seq.checked_add(1).ok_or("journal sequence exhausted")?;
            *slot = seq;
        }
        journal
            .append(&started)
            .map_err(|error| error.to_string())?;
        let mut finished = record.finished.clone();
        if let JournalEntry::AgentFinished { seq: slot, .. } = &mut finished {
            seq = seq.checked_add(1).ok_or("journal sequence exhausted")?;
            *slot = seq;
        }
        journal
            .append(&finished)
            .map_err(|error| error.to_string())?;
        wf_store::append_event(
            new_dir,
            &RunEvent::AgentFinished {
                id: record.agent_id.clone(),
                outcome: record.outcome.clone(),
            },
        )
        .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn copied_summary(records: &[ReusableRecord]) -> Vec<Value> {
    records
        .iter()
        .map(|record| {
            json!({
                "agentId": record.agent_id,
                "key": record.key,
                "outcomeHash": record.outcome_hash,
                "tokens": record.tokens,
                "sandbox": "read-only",
                "effects": false,
                "status": "copied"
            })
        })
        .collect()
}

pub(super) fn fork(
    root: &Path,
    source: &RunDir,
    checkpoint_id: Option<&str>,
    owner: &str,
) -> Result<Value, String> {
    let checkpoint = select_checkpoint(source, checkpoint_id)?;
    let (script, config) = sanitized_inputs(source)?;
    let ancestor = ancestor_hash(source, checkpoint.as_ref())?;
    // Scheduler includes the current repository fingerprint in read-only agent keys.
    // Without that binding even an identical prompt could refer to changed files.
    let cursor = checkpoint
        .as_ref()
        .map_or(u64::MAX, |cp| cp["cursor"].as_u64().unwrap_or_default());
    let records = if config.invalidate_on_git_change {
        collect_reusable(source, cursor)?
    } else {
        Vec::new()
    };
    let new_dir = crate::commands::prepare_run(root, &script, &config)?;
    let mut cleanup = Cleanup(Some(new_dir.clone()));
    write_copied_records(&new_dir, &records)?;
    let source_id = crate::commands::run_id(source)?;
    let new_id = crate::commands::run_id(&new_dir)?;
    let checkpoint_hash = checkpoint
        .as_ref()
        .map(|value| serde_json::to_vec(value).map(|bytes| crate::commands::digest(&bytes)))
        .transpose()
        .map_err(|error| error.to_string())?;
    let copied = copied_summary(&records);
    let copied_count = copied.len();
    let provenance = json!({
        "schemaVersion": 1,
        "runId": new_id,
        "forkedFrom": source_id,
        "ancestorRunId": source_id,
        "ancestorHash": ancestor,
        "checkpointId": checkpoint_id,
        "checkpointHash": checkpoint_hash,
        "owner": owner,
        "copiedRecords": copied,
        "copiedCount": copied_count
    });
    crate::runner::write_json(&new_dir.path().join("provenance.json"), &provenance)?;
    RunnerState {
        status: "prepared".into(),
        pid: None,
        paused: false,
        endpoint: None,
        updated_at: None,
    }
    .save(&new_dir)?;
    cleanup.0 = None;
    Ok(json!({
        "op": "fork",
        "runId": new_id.clone(),
        "newRunId": new_id,
        "sourceRunId": source_id.clone(),
        "forkedFrom": source_id,
        "ancestorHash": ancestor.clone(),
        "checkpointId": checkpoint_id,
        "checkpointHash": checkpoint_hash.clone(),
        "owner": owner,
        "status": "prepared",
        "prepared": true,
        "automaticLaunch": false,
        "launched": false,
        "copiedRecords": provenance["copiedRecords"].clone(),
        "copiedCount": copied_count,
        "provenance": "provenance.json"
    }))
}
