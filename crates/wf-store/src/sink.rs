//! Persist scheduler observations and logical agent outcomes under one run lease.
use crate::{Journal, JournalEntry, RunDir, RunLock, StoreError, append_event, read_events};
use std::{collections::BTreeMap, sync::Mutex};
use wf_core::{AgentEvent, EventSink, HostRead, RunEvent};

#[derive(Debug)]
struct SinkState {
    journal: Journal,
    seq: u64,
    tokens: BTreeMap<String, u64>,
}

#[derive(Debug)]
pub struct RunSink {
    dir: RunDir,
    _lock: RunLock,
    state: Mutex<SinkState>,
}

impl RunSink {
    /// # Errors
    /// Returns `AlreadyRunning`, corruption or filesystem errors before any runner writes.
    pub fn acquire(dir: RunDir) -> Result<Self, StoreError> {
        let lock = RunLock::acquire(&dir)?;
        let journal = Journal::open(dir.journal_path())?;
        let entries = journal.read_all()?;
        recover_outcomes(&dir, &entries)?;
        let seq = entries
            .iter()
            .filter_map(JournalEntry::seq)
            .max()
            .unwrap_or(0);
        Ok(Self {
            dir,
            _lock: lock,
            state: Mutex::new(SinkState {
                journal,
                seq,
                tokens: BTreeMap::new(),
            }),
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

    fn emit_locked(&self, state: &mut SinkState, event: &RunEvent) -> Result<(), StoreError> {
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
                state.tokens.insert(id.clone(), 0);
            }
            RunEvent::AgentUpdate {
                id,
                event: AgentEvent::Tokens { input, output },
            } => {
                let tokens = state.tokens.entry(id.clone()).or_default();
                *tokens = tokens.saturating_add(input.saturating_add(*output));
            }
            RunEvent::AgentFinished { id, outcome } => {
                state.journal.append(&JournalEntry::AgentFinished {
                    seq: next,
                    agent_id: id.clone(),
                    outcome: outcome.clone(),
                    tokens: state.tokens.remove(id).unwrap_or(0),
                })?;
                state.seq = next;
            }
            _ => {}
        }
        append_event(&self.dir, event)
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

impl EventSink for RunSink {
    fn record_host_read(&self, read: &HostRead) -> Result<(), String> {
        let mut state = self.state.lock().map_err(|_| "run sink lock poisoned")?;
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
            .map_err(|e| e.to_string())?;
        state.seq = seq;
        Ok(())
    }

    fn emit(&self, event: &RunEvent) -> Result<(), String> {
        let mut state = self.state.lock().map_err(|_| "run sink lock poisoned")?;
        self.emit_locked(&mut state, event)
            .map_err(|error| error.to_string())
    }
}
