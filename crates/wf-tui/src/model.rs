use std::collections::{BTreeMap, BTreeSet, VecDeque};
use wf_core::{AgentEvent, AgentOutcome, AgentSpec, RunEvent, RunStatus, ToolStatus};

const HISTORY_LIMIT: usize = 500;
const TOOL_TAIL_LIMIT: usize = 50;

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
    pub fn tokens(&self) -> u64 {
        self.usage.gross_total()
    }
    fn observe(&mut self, event: &AgentEvent) {
        if matches!(
            event,
            AgentEvent::Activity { .. }
                | AgentEvent::ActivityDelta { .. }
                | AgentEvent::ToolCall { .. }
        ) {
            if self.activity.len() == 200 {
                self.activity.pop_front();
                self.activity_dropped = self.activity_dropped.saturating_add(1);
            }
            let mut event = event.clone();
            if let AgentEvent::ToolCall {
                detail: Some(detail),
                ..
            } = &mut event
            {
                detail.output_tail = None;
            }
            self.activity.push_back(event);
        }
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
            AgentEvent::UsageUpdate { usage } => self.pending_usage = Some(*usage),
            AgentEvent::ApprovalWait { .. }
            | AgentEvent::Heartbeat
            | AgentEvent::Activity { .. }
            | AgentEvent::ActivityDelta { .. } => {}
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
    pub total: usize,
    pub finished: usize,
    pub running: usize,
    pub failed: usize,
    pub stopped: usize,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RunModel {
    pub watcher: bool,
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
        match event {
            RunEvent::RunStarted {
                run_id,
                name,
                phases,
            } => {
                self.started = true;
                self.run_id.clone_from(run_id);
                self.name.clone_from(name);
                for title in phases {
                    self.ensure_phase(title);
                }
                self.terminal = None;
                self.entered_phases.clear();
                self.current_phase = None;
                self.result = None;
                self.paused = false;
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
                agent.defaults.clone_from(defaults);
                agent.phase = phase;
                agent.attempt = *attempt;
                agent.state = AgentState::Running;
                agent.reused = false;
                agent.outcome = None;
            }
            RunEvent::AgentUpdate { id, event } => self.agent(id).observe(event),
            RunEvent::AgentFinished { id, outcome } => self.agent(id).finish(outcome),
            RunEvent::AgentReused { id, outcome, .. } => {
                let agent = self.agent(id);
                agent.finish(outcome);
                agent.reused = true;
            }
            RunEvent::Retry {
                id,
                attempt,
                reason,
            } => {
                let agent = self.agent(id);
                agent.attempt = *attempt;
                agent.state = AgentState::Running;
                remember(
                    &mut agent.diagnostics,
                    &mut agent.diagnostics_dropped,
                    format!("Retry {attempt}: {reason}"),
                );
            }
            RunEvent::Paused { paused } => self.paused = *paused,
            RunEvent::ChildStarted { .. }
            | RunEvent::ChildFinished { .. }
            | RunEvent::ApprovalRequested { .. }
            | RunEvent::ApprovalResolved { .. } => {}
            RunEvent::Log { message } => {
                remember(&mut self.logs, &mut self.logs_dropped, message.clone());
            }
            RunEvent::Limit { message } => {
                remember(&mut self.limits, &mut self.limits_dropped, message.clone());
            }
            RunEvent::RunFinished { status, result } => {
                self.terminal = Some(status.clone());
                self.result.clone_from(result);
                self.paused = false;
            }
        }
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
            .fold(0_u64, |sum, agent| sum.saturating_add(agent.tokens()))
    }
    #[must_use]
    pub fn phase_counts(&self, phase: &str) -> PhaseCounts {
        let mut counts = PhaseCounts::default();
        for agent in self.agents.values().filter(|a| a.phase == phase) {
            counts.total += 1;
            if matches!(agent.state, AgentState::Running | AgentState::Queued) {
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
