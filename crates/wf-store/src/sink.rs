//! Persist scheduler observations and logical agent outcomes under one run lease.
use crate::{
    Journal, JournalEntry, RunDir, RunLock, StoreError, append_event, checkpoint, events::EventLog,
    read_events,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    sync::mpsc::{self, SyncSender, TrySendError},
    thread::{self, JoinHandle},
};
use wf_core::{AgentEvent, EventSink, HostRead, PersistFuture, RunEvent, TokenUsage};

const MAX_CONTEXT_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug)]
struct SinkState {
    dir: RunDir,
    journal: Journal,
    events: EventLog,
    _lock: RunLock,
    seq: u64,
    attempt: u32,
    phase: Option<String>,
    fingerprint: Option<String>,
    tokens: BTreeMap<String, TokenUsage>,
}

type Persist = Box<dyn FnOnce(&mut SinkState) -> Result<(), String> + Send>;

enum Reply {
    Sync(mpsc::Sender<Result<(), String>>),
    Async(tokio::sync::oneshot::Sender<Result<(), String>>),
}

struct Write {
    persist: Persist,
    reply: Option<Reply>,
}

#[derive(Debug)]
pub struct RunSink {
    writer: Option<SyncSender<Write>>,
    worker: Option<JoinHandle<()>>,
}

fn write_loop(mut state: SinkState, input: mpsc::Receiver<Write>) {
    let mut deferred_error = None;
    for Write { persist, reply } in input {
        let outcome = match &deferred_error {
            Some(error) => Err(String::clone(error)),
            None => persist(&mut state),
        };
        match reply {
            Some(Reply::Sync(reply)) => {
                let _ = reply.send(outcome);
            }
            Some(Reply::Async(reply)) => {
                let _ = reply.send(outcome);
            }
            None => {
                if let Err(error) = outcome {
                    deferred_error = Some(error);
                }
            }
        }
    }
}

impl Drop for RunSink {
    fn drop(&mut self) {
        drop(self.writer.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl RunSink {
    /// # Errors
    /// Returns `AlreadyRunning`, corruption or filesystem errors before any runner writes.
    pub fn acquire(dir: &RunDir) -> Result<Self, StoreError> {
        Self::open_locked(RunLock::acquire(dir)?)
    }

    /// # Errors
    /// Reports unreadable or corrupt journal and event logs under the run lease.
    pub fn open_locked(lock: RunLock) -> Result<Self, StoreError> {
        Self::open_with_capacity(lock, 20_256)
    }

    fn open_with_capacity(lock: RunLock, capacity: usize) -> Result<Self, StoreError> {
        let dir = lock.run_dir().clone();
        let journal = Journal::open(dir.journal_path())?;
        let entries = journal.read_all()?;
        recover_outcomes(&dir, &entries)?;
        let seq = entries
            .iter()
            .filter_map(JournalEntry::seq)
            .max()
            .unwrap_or(0);
        let (attempt, phase) = observed_state(&dir)?;
        let events = EventLog::open(&dir)?;
        let path = dir.path().to_owned();
        // The script's bounded log and notice streams fit without waiting on a journal fsync.
        let (writer, input) = mpsc::sync_channel(capacity);
        let state = SinkState {
            dir,
            journal,
            events,
            _lock: lock,
            seq,
            attempt,
            phase,
            fingerprint: None,
            tokens: BTreeMap::new(),
        };
        let worker = thread::Builder::new()
            .name("codex-wf-run-writer".into())
            .spawn(move || write_loop(state, input))
            .map_err(|source| StoreError::Io { path, source })?;
        Ok(Self {
            writer: Some(writer),
            worker: Some(worker),
        })
    }

    fn sender(&self) -> Result<&SyncSender<Write>, String> {
        self.writer
            .as_ref()
            .ok_or_else(|| "run writer is closed".into())
    }

    fn persist(
        &self,
        operation: impl FnOnce(&mut SinkState) -> Result<(), String> + Send + 'static,
    ) -> PersistFuture<'_> {
        Box::pin(async move {
            let sender = self.sender()?;
            let (reply, acknowledged) = tokio::sync::oneshot::channel();
            let write = Write {
                persist: Box::new(operation),
                reply: Some(Reply::Async(reply)),
            };
            match sender.try_send(write) {
                Ok(()) => {}
                Err(TrySendError::Full(write)) => {
                    let sender = sender.clone();
                    tokio::task::spawn_blocking(move || {
                        sender.send(write).map_err(|_| "run writer is closed")
                    })
                    .await
                    .map_err(|error| error.to_string())??;
                }
                Err(TrySendError::Disconnected(_)) => return Err("run writer is closed".into()),
            }
            acknowledged
                .await
                .map_err(|_| "run writer dropped its acknowledgement".to_owned())?
        })
    }

    fn persist_sync(
        &self,
        operation: impl FnOnce(&mut SinkState) -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        let (reply, acknowledgement) = mpsc::channel();
        self.sender()?
            .send(Write {
                persist: Box::new(operation),
                reply: Some(Reply::Sync(reply)),
            })
            .map_err(|_| "run writer is closed")?;
        acknowledgement
            .recv()
            .map_err(|_| "run writer dropped its acknowledgement")?
    }

    /// # Errors
    /// Reports an unsuccessful append before replacing the repository replay history.
    pub fn invalidate_repo(&self) -> Result<(), String> {
        self.persist_sync(|state| {
            let seq = state
                .seq
                .checked_add(1)
                .ok_or("journal sequence exhausted")?;
            state
                .journal
                .append(&JournalEntry::RepoInvalidated { seq })
                .map_err(|e| e.to_string())?;
            state.seq = seq;
            Ok(())
        })
    }

    /// # Errors
    /// Reports a poisoned lock or unsuccessful durable journal append.
    pub fn record_revision(&self, revision: u32, sha256: String) -> Result<(), String> {
        self.persist_sync(move |state| {
            state
                .journal
                .append(&JournalEntry::ScriptRevision { revision, sha256 })
                .map_err(|error| error.to_string())
        })
    }

    fn emit_locked(state: &mut SinkState, event: &RunEvent) -> Result<(), String> {
        let next = state
            .seq
            .checked_add(1)
            .ok_or_else(|| "journal sequence exhausted".to_owned())?;
        match event {
            RunEvent::AgentStarted {
                id,
                key,
                spec,
                attempt,
                ..
            } => {
                state
                    .journal
                    .append(&JournalEntry::AgentStarted {
                        seq: next,
                        agent_id: id.clone(),
                        key: key.clone(),
                        sandbox: spec.sandbox,
                        isolated: spec.isolation.is_some(),
                        phase: spec.phase.clone(),
                    })
                    .map_err(|error| error.to_string())?;
                state.seq = next;
                state.attempt = state.attempt.max(*attempt);
                state.tokens.remove(id);
            }
            RunEvent::Retry { attempt, .. } => {
                state.attempt = state.attempt.max(*attempt);
            }
            RunEvent::AgentUpdate {
                id,
                event: AgentEvent::Tokens { usage },
            } => {
                state
                    .tokens
                    .entry(id.clone())
                    .or_default()
                    .accumulate(*usage);
            }
            RunEvent::AgentFinished { id, outcome } => {
                let usage = state.tokens.remove(id);
                state
                    .journal
                    .append(&JournalEntry::AgentFinished {
                        seq: next,
                        agent_id: id.clone(),
                        outcome: outcome.clone(),
                        tokens: usage.map_or(0, TokenUsage::gross_total),
                        usage,
                    })
                    .map_err(|error| error.to_string())?;
                state.seq = next;
            }
            _ => {}
        }
        state
            .events
            .append(event)
            .map_err(|error| error.to_string())?;
        capture_boundary(state, event)
    }
}

fn observed_state(dir: &RunDir) -> Result<(u32, Option<String>), StoreError> {
    let mut attempt = 1;
    let mut phase = None;
    for event in read_events(dir)? {
        match event {
            RunEvent::AgentStarted {
                attempt: observed, ..
            }
            | RunEvent::Retry {
                attempt: observed, ..
            } => attempt = attempt.max(observed),
            RunEvent::Phase { title } => phase = Some(title),
            RunEvent::RunFinished { .. } => phase = None,
            _ => {}
        }
    }
    Ok((attempt, phase))
}

fn digest_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    encoded
}

fn optional_file_hash(path: &Path) -> Option<String> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || wf_core::is_symlink_metadata(&metadata) {
        return None;
    }
    if metadata.len() > MAX_CONTEXT_BYTES {
        return None;
    }
    fs::read(path).ok().map(|bytes| digest_hex(&bytes))
}

fn plan_metadata(
    entries: &[JournalEntry],
    revision: Option<u32>,
    fallback_sha: Option<String>,
) -> (Value, Option<String>, Vec<String>) {
    let mut version = revision.map_or_else(
        || {
            if fallback_sha.is_some() {
                json!(1)
            } else {
                Value::Null
            }
        },
        |value| json!(value),
    );
    let mut sha = fallback_sha;
    let mut dependencies = BTreeSet::new();
    for entry in entries.iter().rev() {
        let JournalEntry::HostRead { read, .. } = entry else {
            continue;
        };
        let Ok(value) = &read.result else {
            continue;
        };
        if value.get("type").and_then(Value::as_str) != Some("team_snapshot") {
            continue;
        }
        let Some(plan) = value.get("plan") else {
            continue;
        };
        if let Some(plan_version) = plan.get("planVersion") {
            version.clone_from(plan_version);
        }
        sha = serde_json::to_vec(plan)
            .ok()
            .map(|bytes| digest_hex(&bytes));
        if let Some(tasks) = plan.get("tasks").and_then(Value::as_array) {
            for task in tasks {
                let Some(deps) = task.get("dependsOn").and_then(Value::as_array) else {
                    continue;
                };
                for dep in deps.iter().filter_map(Value::as_str) {
                    dependencies.insert(dep.to_owned());
                }
            }
        }
        break;
    }
    (version, sha, dependencies.into_iter().collect())
}

fn boundary_context(
    state: &mut SinkState,
    kind: &str,
    phase: Option<&str>,
    event: &RunEvent,
    cursor: u64,
) -> Value {
    let dir = state.dir.path();
    let run_id = dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_owned();
    let entries = crate::read_journal(state.dir.journal_path()).unwrap_or_default();
    let (revision, revision_sha) = entries
        .iter()
        .rev()
        .find_map(|entry| match entry {
            JournalEntry::ScriptRevision { revision, sha256 } => {
                Some((Some(*revision), Some(sha256.clone())))
            }
            _ => None,
        })
        .unwrap_or((None, None));
    let script_path = revision
        .map(|value| dir.join(format!("script-{value}.js")))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| state.dir.script_path());
    let source_hash = optional_file_hash(&script_path).or(revision_sha);
    let config_hash = optional_file_hash(&dir.join("run.json"));
    let input_hash = optional_file_hash(&dir.join("args.json"));
    let meta_hash = optional_file_hash(&dir.join("meta.json"));
    let (plan_version, plan_sha, dependencies) =
        plan_metadata(&entries, revision, source_hash.clone());
    let fingerprint = digest_hex(
        format!("{source_hash:?}|{config_hash:?}|{input_hash:?}|{meta_hash:?}|{plan_sha:?}")
            .as_bytes(),
    );
    let before = state.fingerprint.replace(fingerprint.clone());
    let partial = source_hash.is_none() || config_hash.is_none() || input_hash.is_none();
    let mut context = json!({
        "runId": run_id,
        "attempt": state.attempt,
        "cursor": cursor,
        "scriptRevision": revision,
        "planVersion": plan_version,
        "planSha256": plan_sha,
        "sourceHash": source_hash,
        "configHash": config_hash,
        "inputHash": input_hash,
        "metaHash": meta_hash,
        "dependencies": dependencies,
        "sources": [{"kind": "script", "path": "script.js", "sha256": source_hash}],
        "inputs": [
            {"kind": "args", "path": "args.json", "sha256": input_hash},
            {"kind": "meta", "path": "meta.json", "sha256": meta_hash}
        ],
        "config": {"path": "run.json", "sha256": config_hash},
        "fingerprints": {"before": before, "after": fingerprint},
        "boundary": kind,
        "phase": phase,
        "partial": partial,
    });
    if let RunEvent::RunFinished { status, .. } = event {
        context["status"] = serde_json::to_value(status).unwrap_or(Value::Null);
    }
    context
}

fn capture_checkpoint(
    state: &mut SinkState,
    kind: &str,
    phase: Option<&str>,
    event: &RunEvent,
) -> Result<(), String> {
    let cursor = state.seq;
    let context = boundary_context(state, kind, phase, event, cursor);
    checkpoint::capture(&state.dir, kind, cursor, context, Vec::new())?;
    Ok(())
}

fn capture_boundary(state: &mut SinkState, event: &RunEvent) -> Result<(), String> {
    match event {
        RunEvent::Phase { title } => {
            if let Some(previous) = state.phase.take() {
                capture_checkpoint(state, "phase_end", Some(&previous), event)?;
            }
            capture_checkpoint(state, "phase", Some(title), event)?;
            state.phase = Some(title.clone());
        }
        RunEvent::RunFinished { .. } => {
            if let Some(previous) = state.phase.take() {
                capture_checkpoint(state, "phase_end", Some(&previous), event)?;
            }
            capture_checkpoint(state, "finish", None, event)?;
        }
        _ => {}
    }
    Ok(())
}

// The fsynced journal is write-ahead: an event append can fail after its outcome
// commits. Repair that missing observation under the exclusive lease, exactly once.
fn recover_outcomes(dir: &RunDir, entries: &[JournalEntry]) -> Result<(), StoreError> {
    let events = read_events(dir)?;
    let mut outcomes = BTreeMap::new();
    for (index, event) in events.iter().enumerate() {
        if let RunEvent::AgentFinished { id, outcome } | RunEvent::AgentReused { id, outcome, .. } =
            event
            && let Some(previous) = outcomes.insert(id, outcome)
            && previous != outcome
        {
            return Err(StoreError::Corrupt {
                line: index + 1,
                message: format!("conflicting outcomes for {id}"),
            });
        }
    }
    for entry in entries {
        if let JournalEntry::AgentFinished {
            agent_id, outcome, ..
        } = entry
        {
            match outcomes.get(agent_id) {
                Some(recorded) if *recorded != outcome => {
                    return Err(StoreError::Corrupt {
                        line: 0,
                        message: format!("journal/event outcome mismatch for {agent_id}"),
                    });
                }
                Some(_) => {}
                None => append_event(
                    dir,
                    &RunEvent::AgentFinished {
                        id: agent_id.clone(),
                        outcome: outcome.clone(),
                    },
                )?,
            }
        }
    }
    Ok(())
}

fn record_host_read_locked(state: &mut SinkState, read: &HostRead) -> Result<(), String> {
    let seq = state
        .seq
        .checked_add(1)
        .ok_or("journal sequence exhausted")?;
    state
        .journal
        .append(&JournalEntry::HostRead {
            seq,
            read: read.clone(),
        })
        .map_err(|error| error.to_string())?;
    state.seq = seq;
    Ok(())
}

impl EventSink for RunSink {
    fn emit(&self, event: &RunEvent) -> Result<(), String> {
        let event = event.clone();
        if matches!(
            event,
            RunEvent::Log { .. } | RunEvent::Phase { .. } | RunEvent::Limit { .. }
        ) {
            return self
                .sender()?
                .try_send(Write {
                    persist: Box::new(move |state| Self::emit_locked(state, &event)),
                    reply: None,
                })
                .map_err(|error| match error {
                    TrySendError::Full(_) => "run writer queue is full".into(),
                    TrySendError::Disconnected(_) => "run writer is closed".into(),
                });
        }
        self.persist_sync(move |state| Self::emit_locked(state, &event))
    }

    fn emit_async(&self, event: RunEvent) -> PersistFuture<'_> {
        self.persist(move |state| Self::emit_locked(state, &event))
    }

    fn record_host_read(&self, read: &HostRead) -> Result<(), String> {
        let read = read.clone();
        self.persist_sync(move |state| record_host_read_locked(state, &read))
    }

    fn record_host_read_async(&self, read: HostRead) -> PersistFuture<'_> {
        self.persist(move |state| record_host_read_locked(state, &read))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn digest(bytes: &[u8]) -> String {
        digest_hex(bytes)
    }

    fn values_for_key<'a>(
        value: &'a serde_json::Value,
        key: &str,
        found: &mut Vec<&'a serde_json::Value>,
    ) {
        match value {
            serde_json::Value::Object(map) => {
                for (name, child) in map {
                    if name == key {
                        found.push(child);
                    }
                    values_for_key(child, key, found);
                }
            }
            serde_json::Value::Array(items) => {
                for child in items {
                    values_for_key(child, key, found);
                }
            }
            _ => {}
        }
    }

    fn key_values<'a>(value: &'a serde_json::Value, key: &str) -> Vec<&'a serde_json::Value> {
        let mut found = Vec::new();
        values_for_key(value, key, &mut found);
        found
    }

    #[test]
    fn run_sink_captures_phase_and_finish_checkpoints_with_hashed_inputs() {
        let root = tempfile::tempdir().unwrap();
        let dir = RunDir::create(root.path(), "sink-checkpoint-fixture").unwrap();
        let source = b"export const meta={name:'cp',description:'fixture'};return 1;";
        let config = br#"{"cwd":".","args":{"goal":"x"}}"#;
        let args = br#"{"goal":"x"}"#;
        let meta = br#"{"name":"cp","description":"fixture"}"#;
        std::fs::write(dir.script_path(), source).unwrap();
        std::fs::write(dir.path().join("run.json"), config).unwrap();
        std::fs::write(dir.path().join("args.json"), args).unwrap();
        std::fs::write(dir.path().join("meta.json"), meta).unwrap();
        let sink = RunSink::acquire(&dir).unwrap();
        let spec = wf_core::AgentSpec::new("fixture");
        sink.emit(&RunEvent::AgentStarted {
            id: "agent-1".into(),
            key: wf_core::agent_key(&spec, 0),
            spec: Box::new(spec),
            attempt: 3,
            defaults: None,
        })
        .unwrap();
        sink.emit(&RunEvent::Phase {
            title: "Build".into(),
        })
        .unwrap();
        sink.emit(&RunEvent::RunFinished {
            status: wf_core::RunStatus::Completed,
            result: None,
        })
        .unwrap();
        drop(sink);

        let listed = crate::checkpoint::list(&dir).unwrap();
        let text = listed.to_string();
        assert!(text.contains("phase"), "{text}");
        assert!(text.contains("finish"), "{text}");
        assert!(!text.contains("Build"));
        let path = dir.path().join("checkpoints/cp-00000001.json");
        let text = std::fs::read_to_string(path).unwrap();
        assert!(text.contains("Build"), "{text}");
        assert!(text.contains(&digest(source)), "{text}");
        assert!(text.contains(&digest(config)), "{text}");
        assert!(text.contains(&digest(args)), "{text}");
        assert!(
            key_values(&listed, "attempt")
                .iter()
                .any(|value| value.as_u64() == Some(3)),
            "{text}"
        );
        assert!(
            key_values(&listed, "cursor")
                .iter()
                .any(|value| value.as_u64().is_some_and(|cursor| cursor >= 1)),
            "{text}"
        );
        assert!(
            key_values(&listed, "partial")
                .iter()
                .any(|value| value.as_bool() == Some(false)),
            "{text}"
        );
    }

    #[tokio::test]
    async fn saturated_writer_queue_reports_failure_without_losing_acknowledged_events() {
        let root = tempfile::tempdir().unwrap();
        let dir = RunDir::create(root.path(), "m23-queue").unwrap();
        let lock = RunLock::acquire(&dir).unwrap();
        let sink = Arc::new(RunSink::open_with_capacity(lock, 2).unwrap());
        let (held, holding) = tokio::sync::oneshot::channel();
        let (release, released) = mpsc::channel();
        let worker = tokio::spawn({
            let sink = sink.clone();
            async move {
                sink.persist(move |_| {
                    held.send(()).unwrap();
                    released
                        .recv_timeout(std::time::Duration::from_secs(10))
                        .map_err(|e| e.to_string())
                })
                .await
            }
        });
        holding.await.unwrap();
        let event = |n| RunEvent::Log {
            message: format!("queued-{n}"),
        };
        sink.emit(&event(1)).unwrap();
        sink.emit(&event(2)).unwrap();
        let overflow = sink.emit(&event(3));
        release.send(()).unwrap();
        worker.await.unwrap().unwrap();
        drop(sink);
        assert_eq!(overflow.unwrap_err(), "run writer queue is full");
        assert_eq!(read_events(&dir).unwrap(), [event(1), event(2)]);
    }

    #[tokio::test]
    async fn run_sink_sync_log_does_not_block_on_concurrent_journal_fsync() {
        let root = tempfile::tempdir().unwrap();
        let dir = RunDir::create(root.path(), "sink-fsync-fixture").unwrap();
        let sink = Arc::new(RunSink::acquire(&dir).unwrap());
        let (held, holding) = tokio::sync::oneshot::channel();
        let (release, released) = std::sync::mpsc::channel();
        let journal = tokio::spawn({
            let sink = sink.clone();
            async move {
                sink.persist(move |_| {
                    held.send(()).unwrap();
                    released.recv().unwrap();
                    Ok(())
                })
                .await
            }
        });
        holding.await.unwrap();
        let (logged, received) = std::sync::mpsc::channel();
        let script = std::thread::spawn({
            let sink = sink.clone();
            move || {
                logged
                    .send(sink.emit(&RunEvent::Log {
                        message: "fixture log".into(),
                    }))
                    .unwrap();
            }
        });
        let immediate = received.recv_timeout(std::time::Duration::from_millis(500));
        release.send(()).unwrap();
        script.join().unwrap();
        journal.await.unwrap().unwrap();
        immediate.unwrap().unwrap();
        drop(sink);
        assert_eq!(
            read_events(&dir).unwrap(),
            [RunEvent::Log {
                message: "fixture log".into()
            }]
        );
    }
}
