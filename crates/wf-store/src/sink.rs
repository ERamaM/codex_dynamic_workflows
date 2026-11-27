//! Persist scheduler observations and logical agent outcomes under one run lease.
use crate::{
    Journal, JournalEntry, RunDir, RunLock, StoreError, append_event, events::EventLog, read_events,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use wf_core::{AgentEvent, EventSink, HostRead, PersistFuture, RunEvent, TokenUsage};

#[derive(Debug)]
struct SinkState {
    journal: Journal,
    events: EventLog,
    _lock: RunLock,
    seq: u64,
    tokens: BTreeMap<String, TokenUsage>,
}

#[derive(Debug)]
pub struct RunSink {
    state: Arc<Mutex<SinkState>>,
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
        let dir = lock.run_dir();
        let journal = Journal::open(dir.journal_path())?;
        let entries = journal.read_all()?;
        recover_outcomes(dir, &entries)?;
        let seq = entries
            .iter()
            .filter_map(JournalEntry::seq)
            .max()
            .unwrap_or(0);
        let events = EventLog::open(dir)?;
        Ok(Self {
            state: Arc::new(Mutex::new(SinkState {
                journal,
                events,
                _lock: lock,
                seq,
                tokens: BTreeMap::new(),
            })),
        })
    }

    fn persist(
        &self,
        operation: impl FnOnce(&mut SinkState) -> Result<(), String> + Send + 'static,
    ) -> PersistFuture<'_> {
        let state = self.state.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let mut state = state.lock().map_err(|_| "run sink lock poisoned")?;
                operation(&mut state)
            })
            .await
            .map_err(|error| error.to_string())?
        })
    }

    /// # Errors
    /// Reports an unsuccessful append before replacing the repository replay history.
    pub fn invalidate_repo(&self) -> Result<(), String> {
        let mut state = self.state.lock().map_err(|_| "run sink lock poisoned")?;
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
    }

    /// # Errors
    /// Reports a poisoned lock or unsuccessful durable journal append.
    pub fn record_revision(&self, revision: u32, sha256: String) -> Result<(), String> {
        let mut state = self.state.lock().map_err(|_| "run sink lock poisoned")?;
        state
            .journal
            .append(&JournalEntry::ScriptRevision { revision, sha256 })
            .map_err(|error| error.to_string())
    }

    fn emit_locked(state: &mut SinkState, event: &RunEvent) -> Result<(), StoreError> {
        let next = state
            .seq
            .checked_add(1)
            .ok_or_else(|| StoreError::Corrupt {
                line: 0,
                message: "journal sequence exhausted".into(),
            })?;
        match event {
            RunEvent::AgentStarted { id, key, spec, .. } => {
                state.journal.append(&JournalEntry::AgentStarted {
                    seq: next,
                    agent_id: id.clone(),
                    key: key.clone(),
                    sandbox: spec.sandbox,
                    isolated: spec.isolation.is_some(),
                    phase: spec.phase.clone(),
                })?;
                state.seq = next;
                state.tokens.remove(id);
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
                state.journal.append(&JournalEntry::AgentFinished {
                    seq: next,
                    agent_id: id.clone(),
                    outcome: outcome.clone(),
                    tokens: usage.map_or(0, TokenUsage::gross_total),
                    usage,
                })?;
                state.seq = next;
            }
            _ => {}
        }
        state.events.append(event)
    }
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
        let mut state = self.state.lock().map_err(|_| "run sink lock poisoned")?;
        Self::emit_locked(&mut state, event).map_err(|error| error.to_string())
    }

    fn emit_async(&self, event: RunEvent) -> PersistFuture<'_> {
        self.persist(move |state| {
            Self::emit_locked(state, &event).map_err(|error| error.to_string())
        })
    }

    fn record_host_read(&self, read: &HostRead) -> Result<(), String> {
        let mut state = self.state.lock().map_err(|_| "run sink lock poisoned")?;
        record_host_read_locked(&mut state, read)
    }

    fn record_host_read_async(&self, read: HostRead) -> PersistFuture<'_> {
        self.persist(move |state| record_host_read_locked(state, &read))
    }
}
