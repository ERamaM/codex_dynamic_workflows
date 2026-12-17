use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions, TryLockError},
    path::{Path, PathBuf},
};

const STATE_DIR: &str = "channel-rules";
const MAX_PROCESSED: usize = 4096;
const MAX_RUN_HISTORY: usize = 64;
const MAX_CAUSAL_DEPTH: u8 = 8;
const MAX_CAUSAL_NODES: usize = 512;
const CAUSAL_KEYS: [&str; 13] = [
    "causedby",
    "cause",
    "causedbyrule",
    "causedbyworkflow",
    "causedbyrun",
    "causedbyevent",
    "ruleid",
    "parentruleid",
    "causality",
    "causal",
    "workflowrunid",
    "runid",
    "workflowid",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ActiveRule {
    pub cursor: u64,
    pub event_id: String,
    pub workflow: String,
    pub run_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct LaunchMarker {
    pub cursor: u64,
    pub event_id: String,
    pub workflow: String,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub(crate) struct RuleState {
    #[serde(default)]
    pub active: Option<ActiveRule>,
    #[serde(default)]
    pub launching: Option<LaunchMarker>,
    #[serde(default)]
    processed: BTreeMap<String, String>,
    #[serde(default)]
    launched_runs: Vec<String>,
}

impl RuleState {
    #[must_use]
    pub(crate) fn is_processed(&self, cursor: u64, event_id: &str) -> bool {
        self.processed.contains_key(&cursor_key(cursor))
            || self.processed.contains_key(&event_key(event_id))
    }

    pub(crate) fn remember_processed(&mut self, cursor: u64, event_id: &str, run_id: &str) {
        self.processed.insert(cursor_key(cursor), run_id.to_owned());
        self.processed
            .insert(event_key(event_id), run_id.to_owned());
        while self.processed.len() > MAX_PROCESSED {
            let Some(oldest) = self.processed.keys().next().cloned() else {
                break;
            };
            self.processed.remove(&oldest);
        }
    }

    pub(crate) fn remember_run(&mut self, run_id: &str) {
        if self.launched_runs.iter().any(|known| known == run_id) {
            return;
        }
        self.launched_runs.push(run_id.to_owned());
        if self.launched_runs.len() > MAX_RUN_HISTORY {
            self.launched_runs.remove(0);
        }
    }

    #[must_use]
    pub(crate) fn known_runs(&self) -> Vec<String> {
        let mut runs = self.launched_runs.clone();
        if let Some(active) = &self.active
            && !runs.iter().any(|known| known == &active.run_id)
        {
            runs.push(active.run_id.clone());
        }
        runs
    }
}

fn cursor_key(cursor: u64) -> String {
    format!("cursor:{cursor}")
}

fn event_key(event_id: &str) -> String {
    format!("event:{event_id}")
}

#[derive(Debug)]
pub(crate) struct RuleLease {
    _file: File,
}

impl RuleLease {
    pub(crate) fn try_acquire(root: &Path, id: &str) -> Result<Self, String> {
        let directory = ensure_directory(root)?;
        let path = directory.join(format!("{}.lock", crate::commands::digest(id.as_bytes())));
        wf_store::refuse_links(&path).map_err(|error| error.to_string())?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|error| format!("cannot open rule lease: {error}"))?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file }),
            Err(TryLockError::WouldBlock) => {
                Err("rule lease is held by another trigger or active operation".into())
            }
            Err(TryLockError::Error(error)) => Err(format!("rule lease is unavailable: {error}")),
        }
    }
}

pub(crate) fn load(root: &Path, id: &str) -> Result<RuleState, String> {
    let path = state_path(root, id)?;
    if !path.try_exists().map_err(|error| error.to_string())? {
        return Ok(RuleState::default());
    }
    wf_store::refuse_links(&path).map_err(|error| error.to_string())?;
    crate::runner::read_json(&path)
}

pub(crate) fn save(root: &Path, id: &str, state: &RuleState) -> Result<(), String> {
    let path = state_path(root, id)?;
    wf_store::refuse_links(&path).map_err(|error| error.to_string())?;
    crate::runner::write_json(&path, state)
}

fn state_path(root: &Path, id: &str) -> Result<PathBuf, String> {
    let directory = ensure_directory(root)?;
    Ok(directory.join(format!("{}.json", crate::commands::digest(id.as_bytes()))))
}

fn ensure_directory(root: &Path) -> Result<PathBuf, String> {
    let directory = root.join(STATE_DIR);
    wf_store::refuse_links(&directory).map_err(|error| error.to_string())?;
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    wf_store::refuse_links(&directory).map_err(|error| error.to_string())?;
    Ok(directory)
}

pub(crate) fn active_is_terminal(root: &Path, active: &ActiveRule) -> Result<bool, String> {
    let dir = crate::commands::select_run(root, Some(&active.run_id))
        .map_err(|error| format!("active run cannot be verified: {error}"))?;
    let state = crate::runner::status(&dir)
        .map_err(|error| format!("active run status is unavailable: {error}"))?;
    Ok(matches!(
        state.status.as_str(),
        "completed" | "failed" | "stopped" | "interrupted"
    ))
}

pub(crate) fn is_causal_loop(event: &Value, id: &str, workflow: &str, runs: &[String]) -> bool {
    if let Some(event_id) = event.get("eventId").and_then(Value::as_str)
        && runs.iter().any(|run| run == event_id)
    {
        return true;
    }
    let mut targets = vec![id];
    if !workflow.is_empty() {
        targets.push(workflow);
    }
    targets.extend(runs.iter().map(String::as_str));
    let mut budget = MAX_CAUSAL_NODES;
    scan_causal(event, &targets, false, 0, &mut budget)
}

fn scan_causal(
    value: &Value,
    targets: &[&str],
    in_causal: bool,
    depth: u8,
    budget: &mut usize,
) -> bool {
    if *budget == 0 || depth > MAX_CAUSAL_DEPTH {
        return false;
    }
    *budget -= 1;
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                if scan_causal(
                    child,
                    targets,
                    in_causal || is_causal_key(key),
                    depth + 1,
                    budget,
                ) {
                    return true;
                }
            }
            false
        }
        Value::Array(items) => {
            for item in items {
                if scan_causal(item, targets, in_causal, depth + 1, budget) {
                    return true;
                }
            }
            false
        }
        Value::String(text) => {
            in_causal
                && targets
                    .iter()
                    .any(|target| !target.is_empty() && text.contains(target))
        }
        _ => false,
    }
}

fn is_causal_key(key: &str) -> bool {
    let normalized: String = key
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|character| character.to_ascii_lowercase())
        .collect();
    CAUSAL_KEYS.contains(&normalized.as_str())
}
