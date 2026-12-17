use std::collections::{BTreeMap, BTreeSet, VecDeque};
use wf_core::{AgentEvent, AgentOutcome, AgentSpec, RunEvent, RunStatus, TokenUsage, ToolStatus};

const HISTORY_LIMIT: usize = 500;
const TOOL_TAIL_LIMIT: usize = 50;
const DELTA_LIMIT: usize = 4096;
const TRUNCATED: &str = " [truncated]";

fn append_delta(text: &mut String, delta: &str) {
    if delta.len() <= DELTA_LIMIT.saturating_sub(text.len()) {
        if !text.ends_with(TRUNCATED) {
            text.push_str(delta);
        }
        return;
    }
    if text.ends_with(TRUNCATED) {
        return;
    }
    let limit = DELTA_LIMIT - TRUNCATED.len();
    text.truncate(text.floor_char_boundary(text.len().min(limit)));
    text.push_str(&delta[..delta.floor_char_boundary(delta.len().min(limit - text.len()))]);
    text.push_str(TRUNCATED);
}

fn remember(history: &mut Vec<String>, dropped: &mut usize, message: String) {
    if history.len() >= HISTORY_LIMIT {
        history.remove(0);
        *dropped = dropped.saturating_add(1);
    }
    history.push(message);
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum AgentState {
    #[default]
    Queued,
    Running,
    Completed,
    Failed,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCall {
    pub name: String,
    pub status: ToolStatus,
    pub detail: Option<wf_core::ToolDetail>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentModel {
    pub id: String,
    pub revision: u64,
    pub started_ms: Option<u64>,
    pub finished_ms: Option<u64>,
    pub spec: AgentSpec,
    pub phase: String,
    pub state: AgentState,
    pub attempt: u32,
    pub usage: wf_core::TokenUsage,
    pub usage_known: bool,
    pub pending_usage: Option<wf_core::TokenUsage>,
    pub confirmed_model: Option<String>,
    pub confirmed_effort: Option<String>,
    pub tools: Vec<ToolCall>,
    pub diagnostics: Vec<String>,
    pub diagnostics_dropped: usize,
    pub tools_total: usize,
    pub outcome: Option<AgentOutcome>,
    pub reused: bool,
    pub defaults: Option<wf_core::ModelDefaults>,
    pub activity: VecDeque<AgentEvent>,
    pub activity_dropped: usize,
}
impl AgentModel {
    fn new(id: &str, phase: String) -> Self {
        Self {
            id: id.into(),
            revision: 0,
            started_ms: None,
            finished_ms: None,
            spec: AgentSpec::default(),
            phase,
            state: AgentState::Running,
            attempt: 1,
            usage: wf_core::TokenUsage::default(),
            usage_known: false,
            pending_usage: None,
            confirmed_model: None,
            confirmed_effort: None,
            tools: vec![],
            diagnostics: vec![],
            diagnostics_dropped: 0,
            tools_total: 0,
            outcome: None,
            reused: false,
            defaults: None,
            activity: VecDeque::new(),
            activity_dropped: 0,
        }
    }
    #[must_use]
    pub fn label(&self) -> &str {
        self.spec.label.as_deref().unwrap_or(&self.id)
    }
    #[must_use]
    pub fn generation(&self) -> u32 {
        self.attempt.max(1)
    }
    #[must_use]
    pub fn tokens(&self) -> u64 {
        self.usage.gross_total()
    }
    pub(crate) fn live_usage(&self) -> TokenUsage {
        let mut usage = self.usage;
        usage.accumulate(self.pending_usage.unwrap_or_default());
        usage
    }

    pub(crate) fn runtime_seconds(&self, now_ms: Option<u64>) -> Option<u64> {
        Some(
            self.finished_ms
                .or(now_ms)?
                .saturating_sub(self.started_ms?)
                / 1000,
        )
    }

    fn append_stream(&mut self, event: &AgentEvent) -> bool {
        let AgentEvent::ActivityDelta {
            kind,
            item_id,
            delta,
        } = event
        else {
            return false;
        };
        if let Some(index) = self.activity.iter().rposition(|entry|
            matches!(entry, AgentEvent::ActivityDelta {kind: previous, item_id: id, ..} if id == item_id && previous == kind))
            && let Some(mut entry @ AgentEvent::ActivityDelta { .. }) = self.activity.remove(index)
        {
            if let AgentEvent::ActivityDelta { delta: text, .. } = &mut entry {
                append_delta(text, delta);
            }
            self.activity.push_back(entry);
            return true;
        }
        false
    }

    fn observe(&mut self, event: &AgentEvent) {
        self.revision = self.revision.saturating_add(1);
        self.observe_activity(event);
        match event {
            AgentEvent::Tokens { usage } => {
                self.usage_known = true;
                self.pending_usage = None;
                self.usage.accumulate(*usage);
            }
            AgentEvent::ToolCall {
                name,
                status,
                detail,
            } => {
                let cutoff = self.tools.len().saturating_sub(TOOL_TAIL_LIMIT);
                let pending = if *status == ToolStatus::InProgress {
                    None
                } else {
                    self.tools.iter().rposition(|call| {
                        call.name == *name && call.status == ToolStatus::InProgress
                    })
                };
                if let Some(index) = pending {
                    let call = &mut self.tools[index];
                    call.status = *status;
                    if let Some(detail) = detail {
                        let mut detail = detail.clone();
                        if index < cutoff {
                            detail.output_tail = None;
                        }
                        call.detail = Some(detail);
                    }
                } else {
                    if let Some(index) = self.tools.len().checked_sub(TOOL_TAIL_LIMIT)
                        && let Some(detail) = &mut self.tools[index].detail
                    {
                        detail.output_tail = None;
                    }
                    self.tools_total = self.tools_total.saturating_add(1);
                    self.tools.push(ToolCall {
                        name: name.clone(),
                        status: *status,
                        detail: detail.clone(),
                    });
                }
            }
            AgentEvent::Diagnostic { message } => {
                remember(
                    &mut self.diagnostics,
                    &mut self.diagnostics_dropped,
                    message.clone(),
                );
            }
            AgentEvent::Started {
                effective_model,
                effective_effort,
                ..
            } => {
                self.confirmed_model.clone_from(effective_model);
                self.confirmed_effort.clone_from(effective_effort);
            }
            AgentEvent::Configured { overrides } => overrides.apply(&mut self.spec),
            AgentEvent::UsageUpdate { usage } => self.pending_usage = Some(*usage),
            AgentEvent::ApprovalWait { .. }
            | AgentEvent::Heartbeat
            | AgentEvent::Activity { .. }
            | AgentEvent::ActivityDelta { .. } => {}
        }
    }
    fn observe_activity(&mut self, event: &AgentEvent) {
        let appended = self.append_stream(event);
        if !appended
            && matches!(
                event,
                AgentEvent::Activity { .. }
                    | AgentEvent::ActivityDelta { .. }
                    | AgentEvent::ToolCall { .. }
            )
        {
            if self.activity.len() == 200 {
                self.activity.pop_front();
                self.activity_dropped = self.activity_dropped.saturating_add(1);
            }
            let mut event = match event {
                AgentEvent::ActivityDelta {
                    kind,
                    item_id,
                    delta,
                } => {
                    let mut text = String::new();
                    append_delta(&mut text, delta);
                    AgentEvent::ActivityDelta {
                        kind: *kind,
                        item_id: item_id.clone(),
                        delta: text,
                    }
                }
                event => event.clone(),
            };
            if let AgentEvent::ToolCall {
                detail: Some(detail),
                ..
            } = &mut event
            {
                detail.output_tail = None;
            }
            self.activity.push_back(event);
        }
    }

    fn finish(&mut self, outcome: &AgentOutcome) {
        self.pending_usage = None;
        self.state = match outcome {
            AgentOutcome::Completed { .. } => AgentState::Completed,
            AgentOutcome::Failed { .. } => AgentState::Failed,
            AgentOutcome::Stopped => AgentState::Stopped,
        };
        self.outcome = Some(outcome.clone());
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PhaseCounts {
    pub queued: usize,
    pub tokens: u64,
    pub unknown_usage: bool,
    pub total: usize,
    pub finished: usize,
    pub running: usize,
    pub failed: usize,
    pub stopped: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingApproval {
    pub id: String,
    pub agent: String,
    pub kind: String,
    pub summary: String,
    pub expires_in_secs: u64,
    pub allow_for_agent: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildModel {
    pub id: String,
    pub parent: Option<String>,
    pub name: String,
    pub depth: usize,
    pub status: Option<RunStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    pub warning: bool,
    pub message: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RunModel {
    pub watcher: bool,
    pub max_concurrent: Option<usize>,
    pub approvals: BTreeMap<String, PendingApproval>,
    pub children: Vec<ChildModel>,
    pub collapsed_children: BTreeSet<String>,
    pub transcript: VecDeque<LogEntry>,
    pub transcript_dropped: usize,
    #[doc(hidden)]
    pub transcript_revision: u64,
    #[doc(hidden)]
    pub result_revision: u64,
    #[doc(hidden)]
    pub previous_agents: BTreeMap<String, AgentModel>,
    #[doc(hidden)]
    pub previous_usage: TokenUsage,
    #[doc(hidden)]
    pub previous_unknown_usage: usize,
    pub started: bool,
    pub run_id: String,
    pub name: String,
    pub phases: Vec<String>,
    pub entered_phases: BTreeSet<String>,
    pub agents: BTreeMap<String, AgentModel>,
    pub agent_order: Vec<String>,
    pub current_phase: Option<String>,
    pub paused: bool,
    pub terminal: Option<RunStatus>,
    pub result: Option<serde_json::Value>,
    pub logs: Vec<String>,
    pub limits: Vec<String>,
    pub logs_dropped: usize,
    pub limits_dropped: usize,
}
impl RunModel {
    pub(crate) fn distinct_limits(&self) -> Vec<&str> {
        let mut seen = BTreeSet::new();
        self.limits
            .iter()
            .map(String::as_str)
            .chain(self.result_limits())
            .filter(|message| seen.insert(*message))
            .collect()
    }
    fn ensure_phase(&mut self, title: &str) {
        if !self.phases.iter().any(|p| p == title) {
            self.phases.push(title.into());
        }
    }
    fn agent(&mut self, id: &str) -> &mut AgentModel {
        let phase = self
            .current_phase
            .clone()
            .unwrap_or_else(|| "No phase".into());
        self.agent_in_phase(id, phase)
    }
    fn agent_in_phase(&mut self, id: &str, phase: String) -> &mut AgentModel {
        if !self.agents.contains_key(id) {
            self.ensure_phase(&phase);
            self.agent_order.push(id.into());
        }
        self.agents
            .entry(id.into())
            .or_insert_with(|| AgentModel::new(id, phase))
    }
    pub fn apply(&mut self, event: &RunEvent) {
        self.apply_observed(event, None);
    }

    pub fn apply_observed(&mut self, event: &RunEvent, observed_ms: Option<u64>) {
        match event {
            RunEvent::RunStarted {
                run_id,
                name,
                phases,
            } => {
                self.reset_attempt();
                self.started = true;
                self.run_id.clone_from(run_id);
                self.name.clone_from(name);
                for title in phases {
                    self.ensure_phase(title);
                }
            }
            RunEvent::Phase { title } => {
                self.ensure_phase(title);
                self.entered_phases.insert(title.clone());
                self.current_phase = Some(title.clone());
            }
            RunEvent::AgentStarted {
                id,
                spec,
                attempt,
                defaults,
                ..
            } => {
                let phase = spec
                    .phase
                    .clone()
                    .or_else(|| self.current_phase.clone())
                    .unwrap_or_else(|| "No phase".into());
                self.ensure_phase(&phase);
                let agent = self.agent_in_phase(id, phase.clone());
                agent.spec = spec.as_ref().clone();
                agent.revision = agent.revision.saturating_add(1);
                agent.started_ms = observed_ms;
                agent.finished_ms = None;
                agent.defaults.clone_from(defaults);
                agent.phase = phase;
                agent.attempt = *attempt;
                agent.state = AgentState::Running;
                agent.reused = false;
                agent.outcome = None;
            }
            RunEvent::AgentUpdate { id, event } => self.agent(id).observe(event),
            RunEvent::AgentFinished { id, outcome } => {
                let agent = self.agent(id);
                agent.revision = agent.revision.saturating_add(1);
                agent.finished_ms = observed_ms;
                agent.finish(outcome);
            }
            RunEvent::AgentReused { id, outcome, .. } => {
                self.reuse_agent(id, outcome);
            }
            RunEvent::Retry {
                id,
                attempt,
                reason,
            } => {
                let agent = self.agent(id);
                agent.attempt = *attempt;
                agent.state = AgentState::Running;
                agent.revision = agent.revision.saturating_add(1);
                agent.started_ms = observed_ms.or(agent.started_ms);
                remember(
                    &mut agent.diagnostics,
                    &mut agent.diagnostics_dropped,
                    format!("Retry {attempt}: {reason}"),
                );
            }
            RunEvent::Paused { paused } => self.paused = *paused,
            RunEvent::Log { message } => {
                remember(&mut self.logs, &mut self.logs_dropped, message.clone());
                self.note(false, message);
            }
            RunEvent::Limit { message } => {
                remember(&mut self.limits, &mut self.limits_dropped, message.clone());
                self.note(true, message);
            }
            RunEvent::RunFinished { status, result } => {
                self.terminal = Some(status.clone());
                self.set_result(result.clone());
                self.paused = false;
                self.approvals.clear();
            }
            other => self.apply_workflow_event(other),
        }
    }

    fn reuse_agent(&mut self, id: &str, outcome: &AgentOutcome) {
        if let Some(agent) = self.agents.get(id).filter(|agent| !agent.reused) {
            // Older event logs can report reuse without a separate RunStarted.
            self.previous_usage.accumulate(agent.usage);
            self.previous_unknown_usage += usize::from(!agent.usage_known);
        } else if let Some(previous) = self.previous_agents.remove(id) {
            self.ensure_phase(&previous.phase);
            self.agent_order.push(id.into());
            self.agents.insert(id.into(), previous);
        }
        let agent = self.agent(id);
        agent.revision = agent.revision.saturating_add(1);
        agent.finish(outcome);
        agent.reused = true;
    }

    fn reset_attempt(&mut self) {
        self.terminal = None;
        self.entered_phases.clear();
        self.current_phase = None;
        self.paused = false;
        self.approvals.clear();
        self.children.clear();
        self.collapsed_children.clear();
        self.set_result(None);
        self.agent_order.clear();
        self.phases.clear();
        for (id, mut agent) in std::mem::take(&mut self.agents) {
            if !agent.reused {
                self.previous_usage.accumulate(agent.usage);
                self.previous_unknown_usage += usize::from(!agent.usage_known);
            }
            if agent.state == AgentState::Completed {
                agent.activity.clear();
                agent.tools.clear();
                agent.diagnostics.clear();
                agent.outcome = None;
                self.previous_agents.insert(id, agent);
            }
        }
    }

    pub fn set_result(&mut self, result: Option<serde_json::Value>) {
        self.result = result;
        self.result_revision = self.result_revision.saturating_add(1);
    }
    fn note(&mut self, warning: bool, message: &str) {
        self.transcript_revision = self.transcript_revision.saturating_add(1);
        if self.transcript.len() >= 12_000 {
            self.transcript.pop_front();
            self.transcript_dropped = self.transcript_dropped.saturating_add(1);
        }
        self.transcript.push_back(LogEntry {
            warning,
            message: message.into(),
        });
    }

    fn apply_workflow_event(&mut self, event: &RunEvent) {
        match event {
            RunEvent::ChildStarted {
                id,
                parent_child_id,
                name,
                depth,
            } => self.children.push(ChildModel {
                id: id.clone(),
                parent: parent_child_id.clone(),
                name: name.clone(),
                depth: *depth,
                status: None,
            }),
            RunEvent::ChildFinished { id, status, .. } => {
                if let Some(child) = self.children.iter_mut().find(|child| child.id == *id) {
                    child.status = Some(status.clone());
                }
            }
            RunEvent::ApprovalRequested {
                request_id,
                agent_id,
                kind,
                summary,
                expires_in_secs,
                allow_for_agent,
            } if *expires_in_secs > 0 => {
                self.approvals.insert(
                    request_id.clone(),
                    PendingApproval {
                        id: request_id.clone(),
                        agent: agent_id.clone(),
                        kind: kind.clone(),
                        summary: summary.clone(),
                        expires_in_secs: *expires_in_secs,
                        allow_for_agent: *allow_for_agent,
                    },
                );
            }
            RunEvent::ApprovalResolved { request_id, .. } => {
                self.approvals.remove(request_id);
            }
            _ => {}
        }
    }

    pub(crate) fn usage(&self) -> TokenUsage {
        self.agents.values().filter(|agent| !agent.reused).fold(
            self.previous_usage,
            |mut total, agent| {
                total.accumulate(agent.live_usage());
                total
            },
        )
    }
    #[must_use]
    pub(crate) fn result_incomplete(&self) -> bool {
        self.result
            .as_ref()
            .and_then(|result| result.get("status"))
            .and_then(serde_json::Value::as_str)
            == Some("incomplete")
    }
    pub(crate) fn result_limits(&self) -> Vec<&str> {
        let Some(result) = &self.result else {
            return Vec::new();
        };
        [
            result.get("limits"),
            result
                .get("coverage")
                .and_then(|coverage| coverage.get("limits")),
        ]
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_array)
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .collect()
    }
    #[must_use]
    pub fn tokens(&self) -> u64 {
        self.agents
            .values()
            .filter(|agent| !agent.reused)
            .fold(self.previous_usage.gross_total(), |sum, agent| {
                sum.saturating_add(agent.tokens())
            })
    }
    #[must_use]
    pub fn phase_counts(&self, phase: &str) -> PhaseCounts {
        let mut counts = PhaseCounts::default();
        for agent in self.agents.values().filter(|a| a.phase == phase) {
            counts.total += 1;
            if !agent.reused {
                counts.tokens = counts
                    .tokens
                    .saturating_add(agent.live_usage().effective_total());
                counts.unknown_usage |= !agent.usage_known && agent.pending_usage.is_none();
            }
            if agent.state == AgentState::Queued {
                counts.queued += 1;
            } else if agent.state == AgentState::Running {
                counts.running += 1;
            } else {
                counts.finished += 1;
            }
            if agent.state == AgentState::Failed {
                counts.failed += 1;
            }
            if agent.state == AgentState::Stopped {
                counts.stopped += 1;
            }
        }
        counts
    }
}
