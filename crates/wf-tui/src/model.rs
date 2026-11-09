use std::collections::{BTreeMap, BTreeSet, VecDeque};
use wf_core::{AgentEvent, AgentOutcome, AgentSpec, RunEvent, RunStatus, ToolStatus};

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
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub usage_known: bool,
    pub tools: Vec<ToolCall>,
    pub diagnostics: Vec<String>,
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
            input_tokens: 0,
            output_tokens: 0,
            usage_known: false,
            tools: vec![],
            diagnostics: vec![],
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
        self.input_tokens.saturating_add(self.output_tokens)
    }
    fn observe(&mut self, event: &AgentEvent) {
        if matches!(
            event,
            AgentEvent::Activity { .. } | AgentEvent::ToolCall { .. }
        ) {
            if self.activity.len() == 200 {
                self.activity.pop_front();
                self.activity_dropped = self.activity_dropped.saturating_add(1);
            }
            self.activity.push_back(event.clone());
        }
        match event {
            AgentEvent::Tokens { input, output } => {
                self.usage_known = true;
                self.input_tokens = self.input_tokens.saturating_add(*input);
                self.output_tokens = self.output_tokens.saturating_add(*output);
            }
            AgentEvent::ToolCall {
                name,
                status,
                detail,
            } => {
                if *status != ToolStatus::InProgress
                    && let Some(call) =
                        self.tools.iter_mut().rev().find(|call| {
                            call.name == *name && call.status == ToolStatus::InProgress
                        })
                {
                    call.status = *status;
                    if detail.is_some() {
                        call.detail.clone_from(detail);
                    }
                } else {
                    self.tools.push(ToolCall {
                        name: name.clone(),
                        status: *status,
                        detail: detail.clone(),
                    });
                }
            }
            AgentEvent::Diagnostic { message } => self.diagnostics.push(message.clone()),
            AgentEvent::Started { .. } | AgentEvent::Heartbeat | AgentEvent::Activity { .. } => {}
        }
    }
    fn finish(&mut self, outcome: &AgentOutcome) {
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
}
impl RunModel {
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
                agent.diagnostics.push(format!("Retry {attempt}: {reason}"));
            }
            RunEvent::Paused { paused } => self.paused = *paused,
            RunEvent::Log { message } => self.logs.push(message.clone()),
            RunEvent::Limit { message } => self.limits.push(message.clone()),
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
