//! Persist scheduler observations and logical agent outcomes under one run lease.
use crate::{
    Journal, JournalEntry, RunDir, RunLock, StoreError, append_event, events::EventLog, read_events,
};
use std::{
    collections::BTreeMap,
    sync::mpsc::{self, SyncSender, TrySendError},
    thread::{self, JoinHandle},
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
        let path = dir.path().to_owned();
        // The script's bounded log and notice streams fit without waiting on a journal fsync.
        let (writer, input) = mpsc::sync_channel(20_256);
        let state = SinkState {
            journal,
            events,
            _lock: lock,
            seq,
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
        let event = event.clone();
        if matches!(
            event,
            RunEvent::Log { .. } | RunEvent::Phase { .. } | RunEvent::Limit { .. }
        ) {
            return self
                .sender()?
                .try_send(Write {
                    persist: Box::new(move |state| {
                        Self::emit_locked(state, &event).map_err(|error| error.to_string())
                    }),
                    reply: None,
                })
                .map_err(|error| match error {
                    TrySendError::Full(_) => "run writer queue is full".into(),
                    TrySendError::Disconnected(_) => "run writer is closed".into(),
                });
        }
        self.persist_sync(move |state| {
            Self::emit_locked(state, &event).map_err(|error| error.to_string())
        })
    }

    fn emit_async(&self, event: RunEvent) -> PersistFuture<'_> {
        self.persist(move |state| {
            Self::emit_locked(state, &event).map_err(|error| error.to_string())
        })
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
