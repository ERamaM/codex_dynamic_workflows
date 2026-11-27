//! Content reuse with a conservative barrier for shared workspace writes.
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::Arc,
};
use wf_core::{AgentEvent, AgentKey, AgentOutcome, AgentSpec, RunEvent, SandboxMode, WorktreeInfo};
use wf_store::{JournalEntry, StoredOutcome};

pub trait WorktreeVerifier: Send + Sync {
    fn unchanged(&self, worktree: &WorktreeInfo) -> bool;
}
struct NoWorktreeReuse;
impl WorktreeVerifier for NoWorktreeReuse {
    fn unchanged(&self, _: &WorktreeInfo) -> bool {
        false
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReuseDecision {
    Reuse(StoredOutcome),
    Run,
}

#[derive(Debug, Clone)]
struct Started {
    key: AgentKey,
    sandbox: SandboxMode,
    isolated: bool,
}
#[derive(Debug, Clone)]
struct Completed {
    started: Started,
    id: String,
    outcome: StoredOutcome,
}

pub struct ReusePolicy {
    completed: BTreeMap<AgentKey, Completed>,
    pub(crate) repo: crate::repo::RepoReads,
    writing_started: bool,
    spent: u64,
    next_id: usize,
    verifier: Arc<dyn WorktreeVerifier>,
}
impl fmt::Debug for ReusePolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReusePolicy")
            .field("completed", &self.completed.len())
            .field("writing_started", &self.writing_started)
            .field("spent", &self.spent)
            .finish_non_exhaustive()
    }
}

impl ReusePolicy {
    /// # Errors
    /// Reports an empty or inconsistent journal instead of inventing cached results.
    pub fn from_journal(entries: &[JournalEntry]) -> Result<Self, String> {
        Self::from_journal_and_events(entries, &[])
    }

    /// Recover known usage from interrupted agents as well as durable outcomes.
    /// Finished journal totals are authoritative, so their events are not counted twice.
    /// # Errors
    /// Reports inconsistent journals or token-counter overflow.
    pub fn from_journal_and_events(
        entries: &[JournalEntry],
        events: &[RunEvent],
    ) -> Result<Self, String> {
        if entries.is_empty() {
            return Err("nothing to resume".into());
        }
        let mut repo = crate::repo::RepoReads::default();
        let mut active = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut completed = BTreeMap::new();
        let mut spent = 0_u64;
        let mut next_id = 0;
        let mut previous_seq = 0;
        let mut writing_started = false;
        for entry in entries {
            let seq = entry.seq();
            if let Some(seq) = seq {
                if seq <= previous_seq {
                    return Err("journal sequence is not increasing".into());
                }
                previous_seq = seq;
            }
            match entry {
                JournalEntry::AgentStarted {
                    agent_id,
                    key,
                    sandbox,
                    isolated,
                    ..
                } => {
                    if !seen.insert(agent_id.clone()) {
                        return Err("duplicate journal agent id".into());
                    }
                    if let Some(number) = agent_id
                        .strip_prefix("agent-")
                        .and_then(|number| number.parse::<usize>().ok())
                    {
                        next_id = next_id.max(number);
                    }
                    active.insert(
                        agent_id.clone(),
                        Started {
                            key: key.clone(),
                            sandbox: *sandbox,
                            isolated: *isolated,
                        },
                    );
                }
                JournalEntry::AgentFinished {
                    agent_id,
                    outcome,
                    tokens,
                    ..
                } => {
                    let started = active
                        .remove(agent_id)
                        .ok_or("journal outcome has no matching start")?;
                    spent = spent
                        .checked_add(*tokens)
                        .ok_or("journal token counter overflow")?;
                    if matches!(outcome, AgentOutcome::Completed { .. }) {
                        completed.insert(
                            started.key.clone(),
                            Completed {
                                started,
                                id: agent_id.clone(),
                                outcome: outcome.clone(),
                            },
                        );
                    } else if started.sandbox == SandboxMode::WorkspaceWrite && !started.isolated {
                        writing_started = true;
                    }
                }
                JournalEntry::HostRead { read, .. } => repo.load(read)?,
                JournalEntry::RepoInvalidated { .. } => repo.invalidate(),
                JournalEntry::ScriptRevision { .. } => {}
            }
        }
        for event in events {
            if let RunEvent::AgentUpdate {
                id,
                event: AgentEvent::Tokens { input, output },
            } = event
                && active.contains_key(id)
            {
                spent = spent
                    .checked_add(*input)
                    .and_then(|total| total.checked_add(*output))
                    .ok_or("interrupted token counter overflow")?;
            }
        }
        writing_started |= active
            .values()
            .any(|started| started.sandbox == SandboxMode::WorkspaceWrite && !started.isolated);
        Ok(Self {
            completed,
            repo,
            writing_started,
            spent,
            next_id: next_id.max(seen.len()),
            verifier: Arc::new(NoWorktreeReuse),
        })
    }

    #[must_use]
    pub fn with_verifier(mut self, verifier: Arc<dyn WorktreeVerifier>) -> Self {
        self.verifier = verifier;
        self
    }
    #[must_use]
    pub fn spent(&self) -> u64 {
        self.spent
    }
    #[must_use]
    pub fn cached_count(&self) -> usize {
        self.completed.len()
    }
    pub(crate) fn next_agent_id(&self) -> usize {
        self.next_id
    }
    pub(crate) fn source_id(&self, key: &AgentKey) -> Option<String> {
        self.completed.get(key).map(|entry| entry.id.clone())
    }

    pub fn decide(&mut self, key: &AgentKey, spec: &AgentSpec) -> ReuseDecision {
        let decision = self.reusable(key, spec);
        if decision == ReuseDecision::Run {
            self.mark_started(spec);
        }
        decision
    }

    pub(crate) fn mark_started(&mut self, spec: &AgentSpec) {
        self.writing_started |=
            spec.sandbox == SandboxMode::WorkspaceWrite && spec.isolation.is_none();
    }

    pub(crate) fn reusable(&self, key: &AgentKey, spec: &AgentSpec) -> ReuseDecision {
        let cached = self.completed.get(key).filter(|entry| {
            entry.started.sandbox == spec.sandbox
                && entry.started.isolated == spec.isolation.is_some()
        });
        if spec.isolation.is_some() {
            if let Some(entry) = cached
                && let AgentOutcome::Completed {
                    worktree: Some(worktree),
                    ..
                } = &entry.outcome
                && self.verifier.unchanged(worktree)
            {
                return ReuseDecision::Reuse(entry.outcome.clone());
            }
            return ReuseDecision::Run;
        }
        if spec.sandbox == SandboxMode::WorkspaceWrite {
            if !self.writing_started
                && let Some(cached) = cached
            {
                return ReuseDecision::Reuse(cached.outcome.clone());
            }
            return ReuseDecision::Run;
        }
        cached.map_or(ReuseDecision::Run, |cached| {
            ReuseDecision::Reuse(cached.outcome.clone())
        })
    }
}
