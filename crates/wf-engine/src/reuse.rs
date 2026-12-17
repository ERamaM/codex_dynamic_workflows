//! Content reuse with a conservative barrier for shared workspace writes.
use std::{collections::BTreeMap, fmt, sync::Arc};
use wf_core::{
    AgentEvent, AgentKey, AgentOutcome, AgentSpec, RunEvent, SandboxMode, TokenUsage, WorktreeInfo,
};
use wf_store::{JournalEntry, StoredOutcome};

mod graph;
pub use graph::{
    PROVENANCE_VERSION, ProvenanceGraph, ProvenanceNode, ProvenanceRead, ProvenanceReads,
};

#[cfg(test)]
mod graph_tests;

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
    phase: Option<String>,
    seq: u64,
    revision: u32,
}
#[derive(Debug, Clone)]
struct Completed {
    started: Started,
    id: String,
    outcome: StoredOutcome,
    finish_seq: u64,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct UsageTotals {
    pub(crate) observed: TokenUsage,
    unattributed: u64,
}

impl UsageTotals {
    pub(crate) fn total(self, mode: wf_core::config::BudgetMode) -> u64 {
        self.observed.total(mode).saturating_add(self.unattributed)
    }

    pub(crate) fn breakdown(self) -> serde_json::Value {
        let mut report = self.observed.breakdown();
        if self.unattributed > 0 {
            report["legacyUnattributed"] = self.unattributed.into();
            report["effectiveTotal"] = self.total(wf_core::config::BudgetMode::Effective).into();
            report["grossTotal"] = self.total(wf_core::config::BudgetMode::Gross).into();
        }
        report
    }

    fn recover_finished(
        &mut self,
        tokens: u64,
        recorded: Option<TokenUsage>,
        observed: Option<TokenUsage>,
    ) -> Result<(), String> {
        if recorded.is_some_and(|usage| usage.gross_total() != tokens) {
            return Err("inconsistent token breakdown in journal".into());
        }
        self.recover(
            tokens,
            recorded.or(observed.filter(|usage| usage.gross_total() == tokens)),
        )
    }

    fn recover(&mut self, tokens: u64, usage: Option<TokenUsage>) -> Result<(), String> {
        self.total(wf_core::config::BudgetMode::Gross)
            .checked_add(tokens)
            .ok_or("journal token counter overflow")?;
        if let Some(usage) = usage {
            self.observed.accumulate(usage);
        } else {
            self.unattributed = self.unattributed.saturating_add(tokens);
        }
        Ok(())
    }
}

pub struct ReusePolicy {
    completed: BTreeMap<AgentKey, Completed>,
    starts: BTreeMap<String, Started>,
    uncertain_writes: BTreeMap<u32, u64>,
    pub(crate) repo: crate::repo::RepoReads,
    writing_started: bool,
    pub(crate) usage: UsageTotals,
    next_id: usize,
    team: Option<crate::team::TeamBoard>,
    team_plan: Option<serde_json::Value>,
    verifier: Arc<dyn WorktreeVerifier>,
    provenance: Option<ProvenanceGraph>,
}
impl fmt::Debug for ReusePolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReusePolicy")
            .field("completed", &self.completed.len())
            .field("writing_started", &self.writing_started)
            .field("spent", &self.spent())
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
    #[allow(clippy::too_many_lines)] // Validate sequence, reuse and audit cutoffs in the same journal pass.
    pub fn from_journal_and_events(
        entries: &[JournalEntry],
        events: &[RunEvent],
    ) -> Result<Self, String> {
        if entries.is_empty() {
            return Err("nothing to resume".into());
        }
        let mut repo = crate::repo::RepoReads::default();
        let mut active = BTreeMap::new();
        let mut starts = BTreeMap::new();
        let mut uncertain_writes = BTreeMap::new();
        let mut completed = BTreeMap::new();
        let mut control_cutoffs = Vec::new();
        let mut usage = UsageTotals::default();
        let mut telemetry = observed_usage(events)?;
        let mut team = None;
        let mut team_plan = None;
        let mut next_id = 0;
        let mut previous_seq = 0;
        let mut revision = 0;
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
                    phase,
                    seq,
                } => {
                    let started = Started {
                        key: key.clone(),
                        sandbox: *sandbox,
                        isolated: *isolated,
                        phase: phase.clone(),
                        seq: *seq,
                        revision,
                    };
                    if starts.insert(agent_id.clone(), started.clone()).is_some() {
                        return Err("duplicate journal agent id".into());
                    }
                    if let Some(number) = agent_id
                        .strip_prefix("agent-")
                        .and_then(|number| number.parse::<usize>().ok())
                    {
                        next_id = next_id.max(number);
                    }
                    active.insert(agent_id.clone(), started);
                }
                JournalEntry::AgentFinished {
                    agent_id,
                    outcome,
                    tokens,
                    usage: recorded_usage,
                    seq,
                } => {
                    let started = active
                        .remove(agent_id)
                        .ok_or("journal outcome has no matching start")?;
                    usage.recover_finished(
                        *tokens,
                        *recorded_usage,
                        telemetry.remove(agent_id.as_str()),
                    )?;
                    if matches!(outcome, AgentOutcome::Completed { .. }) {
                        completed.insert(
                            started.key.clone(),
                            Completed {
                                started,
                                id: agent_id.clone(),
                                outcome: outcome.clone(),
                                finish_seq: *seq,
                            },
                        );
                    } else {
                        mark_uncertain_write(&mut uncertain_writes, &started);
                    }
                }
                JournalEntry::HostRead { read, .. } => {
                    if read.occurrence == crate::team_host::TEAM_OCCURRENCE {
                        let snapshot = crate::team_host::decode_snapshot(read)?
                            .ok_or("invalid team snapshot record")?;
                        team = Some(snapshot.board);
                        team_plan = Some(snapshot.plan);
                    } else if let Some(audit) = wf_core::ControlAudit::from_host_read(read)? {
                        if audit.invalidates_reuse() {
                            let agent_id = &audit.agent_id;
                            let started = starts.get(agent_id).ok_or_else(|| {
                                format!("control audit references unknown agent: {agent_id}")
                            })?;
                            control_cutoffs.push(started.seq);
                        }
                    } else {
                        repo.load(read)?;
                    }
                }
                JournalEntry::RepoInvalidated { .. } => repo.invalidate(),
                JournalEntry::ScriptRevision {
                    revision: current, ..
                } => revision = *current,
            }
        }
        for cutoff in control_cutoffs {
            completed.retain(|_, entry| entry.started.seq < cutoff);
        }
        recover_interrupted(&mut usage, telemetry, &active, &mut uncertain_writes)?;
        restore_legacy_phases(&mut starts, events);
        if let Some(board) = team.as_mut() {
            board.recover();
        }
        let next_id = next_id.max(starts.len());
        Ok(Self {
            completed,
            starts,
            uncertain_writes,
            repo,
            usage,
            next_id,
            team,
            team_plan,
            writing_started: false,
            verifier: Arc::new(NoWorktreeReuse),
            provenance: None,
        })
    }

    /// Invalidate the first selected start or phase and any subsequent cached outcomes.
    /// A workflow can branch on arbitrary JavaScript, so the journal order is a
    /// conservative dependency boundary.
    /// # Errors
    /// Rejects unknown agent IDs, unknown phases and unsupported input sizes.
    pub fn with_selection(
        mut self,
        rerun: &[String],
        from_phase: Option<&str>,
    ) -> Result<Self, String> {
        if rerun.len() > 1000 {
            return Err("rerun accepts at most 1000 agent IDs".into());
        }
        if rerun.is_empty() && from_phase.is_none() {
            return Ok(self);
        }
        let mut cutoff = u64::MAX;
        for id in rerun {
            let started = self
                .starts
                .get(id)
                .ok_or_else(|| format!("resume agent not found: {id}"))?;
            cutoff = cutoff.min(started.seq);
        }
        if let Some(phase) = from_phase {
            let start = self
                .starts
                .values()
                .filter(|started| started.phase.as_deref() == Some(phase))
                .map(|started| started.seq)
                .min()
                .ok_or_else(|| format!("resume phase not found: {phase}"))?;
            cutoff = cutoff.min(start);
        }
        self.completed.retain(|_, entry| entry.finish_seq < cutoff);
        Ok(self)
    }

    #[must_use]
    pub fn with_verifier(mut self, verifier: Arc<dyn WorktreeVerifier>) -> Self {
        self.verifier = verifier;
        self
    }

    /// Attach a proven dependency graph. Nodes covered by the graph follow
    /// selective invalidation; agents without graph nodes keep v2 suffix safety.
    /// # Errors
    /// Rejects an invalid graph before it can authorize selective reuse.
    pub fn with_provenance(mut self, graph: ProvenanceGraph) -> Result<Self, String> {
        graph.validate()?;
        self.provenance = Some(graph);
        Ok(self)
    }

    #[must_use]
    pub fn provenance(&self) -> Option<&ProvenanceGraph> {
        self.provenance.as_ref()
    }

    #[must_use]
    pub fn provenance_mut(&mut self) -> Option<&mut ProvenanceGraph> {
        self.provenance.as_mut()
    }

    /// Invalidate a stable task and its proven descendants.
    /// # Errors
    /// Reports a missing provenance graph or unknown task id.
    pub fn invalidate_provenance(&mut self, task_id: &str) -> Result<Vec<String>, String> {
        self.provenance
            .as_mut()
            .ok_or_else(|| "provenance graph is unavailable".to_owned())?
            .invalidate_task(task_id)
    }
    #[must_use]
    pub fn spent(&self) -> u64 {
        self.usage.total(wf_core::config::BudgetMode::Gross)
    }
    #[must_use]
    pub fn cached_count(&self) -> usize {
        self.completed.len()
    }
    pub(crate) fn next_agent_id(&self) -> usize {
        self.next_id
    }
    pub(crate) fn start_key(&self, id: &str) -> Option<&AgentKey> {
        self.starts.get(id).map(|started| &started.key)
    }
    pub(crate) fn source_id(&self, key: &AgentKey) -> Option<String> {
        self.completed.get(key).map(|entry| entry.id.clone())
    }

    pub(crate) fn take_team(
        &mut self,
    ) -> Result<Option<(crate::team::TeamBoard, serde_json::Value)>, String> {
        match (self.team.take(), self.team_plan.take()) {
            (None, None) => Ok(None),
            (Some(board), Some(plan)) => Ok(Some((board, plan))),
            _ => Err("inconsistent team recovery state".into()),
        }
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
        if let Some(graph) = &self.provenance
            && let Some(node) = graph.node_for_agent(key, spec)
        {
            return self.provenance_reuse(node, key, spec, graph);
        }
        if let Some(graph) = &self.provenance
            && graph
                .nodes()
                .values()
                .any(|node| node.agent_key.as_ref() == Some(key))
        {
            return ReuseDecision::Run;
        }
        self.legacy_reusable(key, spec)
    }

    fn provenance_reuse(
        &self,
        node: &ProvenanceNode,
        key: &AgentKey,
        spec: &AgentSpec,
        graph: &ProvenanceGraph,
    ) -> ReuseDecision {
        if !node.matches_agent(key, spec)
            || !graph.reusable(&node.task_id)
            || !self.uncertain_writes.is_empty()
        {
            return ReuseDecision::Run;
        }
        let cached = self.cached_for(key, spec);
        if spec.isolation.is_some() {
            return self.isolated_reuse(cached);
        }
        cached.map_or(ReuseDecision::Run, |entry| {
            ReuseDecision::Reuse(entry.outcome.clone())
        })
    }

    fn cached_for(&self, key: &AgentKey, spec: &AgentSpec) -> Option<&Completed> {
        self.completed.get(key).filter(|entry| {
            entry.started.sandbox == spec.sandbox
                && entry.started.isolated == spec.isolation.is_some()
        })
    }

    fn isolated_reuse(&self, cached: Option<&Completed>) -> ReuseDecision {
        if let Some(entry) = cached
            && let AgentOutcome::Completed {
                worktree: Some(worktree),
                ..
            } = &entry.outcome
            && self.verifier.unchanged(worktree)
        {
            return ReuseDecision::Reuse(entry.outcome.clone());
        }
        ReuseDecision::Run
    }

    fn legacy_reusable(&self, key: &AgentKey, spec: &AgentSpec) -> ReuseDecision {
        let cached = self.cached_for(key, spec);
        if spec.isolation.is_some() {
            return self.isolated_reuse(cached);
        }
        if spec.sandbox == SandboxMode::WorkspaceWrite {
            if !self.writing_started
                && self.uncertain_writes.is_empty()
                && let Some(cached) = cached
            {
                return ReuseDecision::Reuse(cached.outcome.clone());
            }
            return ReuseDecision::Run;
        }
        cached
            .filter(|cached| {
                !self.writing_started
                    && self.uncertain_writes.range(cached.started.revision..).all(
                        |(revision, start)| {
                            *revision == cached.started.revision && cached.finish_seq < *start
                        },
                    )
            })
            .map_or(ReuseDecision::Run, |cached| {
                ReuseDecision::Reuse(cached.outcome.clone())
            })
    }
}

fn mark_uncertain_write(boundaries: &mut BTreeMap<u32, u64>, started: &Started) {
    if started.sandbox == SandboxMode::WorkspaceWrite && !started.isolated {
        let cutoff = boundaries.entry(started.revision).or_insert(started.seq);
        *cutoff = (*cutoff).min(started.seq);
    }
}

fn recover_interrupted(
    usage: &mut UsageTotals,
    telemetry: BTreeMap<&str, TokenUsage>,
    active: &BTreeMap<String, Started>,
    uncertain_writes: &mut BTreeMap<u32, u64>,
) -> Result<(), String> {
    for (id, observed) in telemetry {
        if active.contains_key(id) {
            usage.recover(observed.gross_total(), Some(observed))?;
        }
    }
    for started in active.values() {
        mark_uncertain_write(uncertain_writes, started);
    }
    Ok(())
}

fn observed_usage(events: &[RunEvent]) -> Result<BTreeMap<&str, TokenUsage>, String> {
    let mut telemetry: BTreeMap<&str, TokenUsage> = BTreeMap::new();
    for event in events {
        if let RunEvent::AgentUpdate {
            id,
            event: AgentEvent::Tokens { usage },
        } = event
        {
            let total = telemetry.entry(id).or_default();
            total
                .gross_total()
                .checked_add(usage.input)
                .and_then(|gross| gross.checked_add(usage.output))
                .ok_or("event token counter overflow")?;
            total.accumulate(*usage);
        }
    }
    Ok(telemetry)
}

fn restore_legacy_phases(starts: &mut BTreeMap<String, Started>, events: &[RunEvent]) {
    // Old journal records did not include phase. The matching event is its source.
    for event in events {
        if let RunEvent::AgentStarted { id, spec, .. } = event
            && let Some(started) = starts.get_mut(id)
            && started.phase.is_none()
        {
            started.phase.clone_from(&spec.phase);
        }
    }
}
