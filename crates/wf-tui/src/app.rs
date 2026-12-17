#[path = "advanced.rs"]
mod advanced;
use crate::{
    AgentFilter, AgentModel, AgentState, Dialog, ProgressRow, RenderState, RunModel, View,
    input::{self, Action},
};
pub use advanced::RetryRequest;
use crossterm::event::KeyEvent;
use wf_core::ControlCommand;

#[derive(Debug)]
pub struct App {
    pub models: Vec<RunModel>,
    pub view: View,
    pub selected: usize,
    pub filter: AgentFilter,
    pub scroll: usize,
    pub expanded: bool,
    pub dialog: Dialog,
    pub quit: bool,
    pub notice: Option<String>,
    run: usize,
    alive: Vec<bool>,
    history: Vec<(View, usize, Option<ProgressCursor>)>,
    progress_cursor: Option<ProgressCursor>,
    agent_cursor: Option<String>,
    confirm_target: Option<String>,
    command_target: Option<String>,
    scroll_limit: Option<usize>,
    save_target: Option<String>,
    save_request: Option<(String, wf_store::Scope)>,
    advanced: advanced::State,
}
#[derive(Debug, Clone)]
struct ProgressCursor {
    run: String,
    row: ProgressRow,
    index: usize,
}
impl App {
    #[must_use]
    pub fn new(models: Vec<RunModel>) -> Self {
        let view = if models.len() == 1 {
            View::Progress
        } else {
            View::Runs
        };
        let alive = vec![false; models.len()];
        let mut app = Self {
            models,
            view,
            selected: 0,
            filter: AgentFilter::All,
            scroll: 0,
            expanded: false,
            dialog: Dialog::None,
            quit: false,
            notice: None,
            run: 0,
            alive,
            history: vec![],
            progress_cursor: None,
            agent_cursor: None,
            confirm_target: None,
            command_target: None,
            scroll_limit: None,
            save_target: None,
            save_request: None,
            advanced: advanced::State::default(),
        };
        app.remember_progress_selection();
        app
    }
    pub fn extend_runs(&mut self, models: Vec<RunModel>) {
        let empty = self.models.is_empty();
        self.models.extend(models);
        self.alive.resize(self.models.len(), false);
        if empty && self.models.len() == 1 {
            self.view = View::Progress;
            self.remember_progress_selection();
        }
    }
    pub fn set_alive(&mut self, id: &str, alive: bool) {
        if let Some(index) = self.models.iter().position(|model| model.run_id == id) {
            self.alive[index] = alive;
        }
    }
    fn run_indices(&self) -> Vec<usize> {
        self.models
            .iter()
            .enumerate()
            .filter(|(index, model)| {
                self.filter
                    .matches_run(model, self.alive.get(*index).copied().unwrap_or(false))
            })
            .map(|(index, _)| index)
            .collect()
    }
    fn selected_run_index(&self) -> Option<usize> {
        if matches!(self.view, View::Runs) {
            self.run_indices().get(self.selected).copied()
        } else {
            self.models.get(self.run).map(|_| self.run)
        }
    }
    #[must_use]
    pub fn selected_run_id(&self) -> Option<&str> {
        self.selected_run_index()
            .and_then(|i| self.models.get(i))
            .map(|m| m.run_id.as_str())
    }
    #[must_use]
    pub fn read_only(&self) -> bool {
        !self
            .selected_run_index()
            .and_then(|i| self.alive.get(i))
            .copied()
            .unwrap_or(false)
    }
    #[must_use]
    pub fn command_run_id(&self) -> Option<&str> {
        self.command_target.as_deref()
    }
    pub fn take_save_request(&mut self) -> Option<(String, wf_store::Scope)> {
        self.save_request.take()
    }
    fn model(&self) -> Option<&RunModel> {
        self.selected_run_index().and_then(|i| self.models.get(i))
    }
    #[must_use]
    pub fn visible_agent_ids(&self) -> Vec<String> {
        let Some(model) = self.model() else {
            return vec![];
        };
        let View::Agents { phase } = &self.view else {
            return vec![];
        };
        model
            .agent_order
            .iter()
            .filter(|id| {
                model
                    .agents
                    .get(*id)
                    .is_some_and(|a| a.phase == *phase && self.filter.matches(a))
            })
            .cloned()
            .collect()
    }
    fn selected_agent(&self) -> Option<&AgentModel> {
        let id = match &self.view {
            View::Detail { agent } | View::Trace { agent } => Some(agent.clone()),
            View::Agents { .. } => self.visible_agent_ids().get(self.selected).cloned(),
            View::Progress => match self.progress_rows().get(self.selected) {
                Some(ProgressRow::Agent(id)) => Some(id.clone()),
                _ => None,
            },
            View::Runs | View::Logs | View::Result | View::Approval { .. } => None,
        }?;
        self.model()?.agents.get(&id)
    }
    fn writable(&mut self) -> bool {
        if self.read_only() {
            self.notice = Some("Read-only: no active runner for this run.".into());
            false
        } else {
            true
        }
    }
    fn move_selection(&mut self, down: bool) {
        let count = match &self.view {
            View::Runs => self.run_indices().len(),
            View::Progress => self.progress_rows().len(),
            View::Agents { .. } => self.visible_agent_ids().len(),
            View::Detail { .. }
            | View::Trace { .. }
            | View::Logs
            | View::Result
            | View::Approval { .. } => {
                self.scroll_by(down);
                return;
            }
        };
        self.selected = if down {
            self.selected.saturating_add(1).min(count.saturating_sub(1))
        } else {
            self.selected.saturating_sub(1)
        };
        self.remember_progress_selection();
    }
    #[must_use]
    pub fn progress_rows(&self) -> Vec<ProgressRow> {
        self.model().map_or_else(Vec::new, |model| {
            crate::views::progress_rows(model, self.filter)
        })
    }
    fn remember_progress_selection(&mut self) {
        if matches!(self.view, View::Progress) {
            self.progress_cursor = self
                .selected_run_id()
                .zip(self.progress_rows().get(self.selected))
                .map(|(run, row)| ProgressCursor {
                    run: run.into(),
                    row: row.clone(),
                    index: self.selected,
                });
        }
        if matches!(self.view, View::Agents { .. }) {
            self.agent_cursor = self.visible_agent_ids().get(self.selected).cloned();
        }
    }
    pub fn reconcile_selection(&mut self) {
        if matches!(self.view, View::Progress) {
            let rows = self.progress_rows();
            if let Some(cursor) = &self.progress_cursor
                && cursor.index == self.selected
                && self.selected_run_id() == Some(cursor.run.as_str())
                && let Some(index) = rows.iter().position(|row| row == &cursor.row)
            {
                self.selected = index;
            }
            self.selected = self.selected.min(rows.len().saturating_sub(1));
            self.remember_progress_selection();
            return;
        }
        if matches!(self.view, View::Agents { .. }) {
            let ids = self.visible_agent_ids();
            if let Some(index) = self
                .agent_cursor
                .as_ref()
                .and_then(|id| ids.iter().position(|candidate| candidate == id))
            {
                self.selected = index;
            } else {
                self.selected = self.selected.min(ids.len().saturating_sub(1));
            }
            self.agent_cursor = ids.get(self.selected).cloned();
            return;
        }
        let count = match &self.view {
            View::Runs => self.run_indices().len(),
            View::Progress => self.progress_rows().len(),
            View::Agents { .. } => self.visible_agent_ids().len(),
            View::Detail { .. }
            | View::Trace { .. }
            | View::Logs
            | View::Result
            | View::Approval { .. } => return,
        };
        self.selected = self.selected.min(count.saturating_sub(1));
    }
    pub fn set_viewport(&mut self, width: u16, height: u16) {
        let at_bottom = self.scroll_limit.is_some_and(|limit| self.scroll >= limit);
        self.advanced.dimensions = (width, height);
        self.scroll_limit = self
            .text_rows()
            .map(|rows| rows.len().saturating_sub(self.visible_lines()));
        if let Some(limit) = self.scroll_limit {
            self.scroll = if at_bottom {
                limit
            } else {
                self.scroll.min(limit)
            };
        }
    }
    fn scroll_by(&mut self, down: bool) {
        self.scroll = if down {
            self.scroll
                .saturating_add(1)
                .min(self.scroll_limit.unwrap_or(usize::MAX))
        } else {
            self.scroll.saturating_sub(1)
        };
    }
    fn enter(&mut self) {
        let next = match &self.view {
            View::Runs => {
                let Some(index) = self.run_indices().get(self.selected).copied() else {
                    return;
                };
                self.run = index;
                View::Progress
            }
            View::Progress => match self.progress_rows().get(self.selected) {
                Some(ProgressRow::Phase(phase)) => View::Agents {
                    phase: phase.clone(),
                },
                Some(ProgressRow::Agent(agent)) => View::Detail {
                    agent: agent.clone(),
                },
                Some(ProgressRow::Child(child)) => {
                    self.toggle_child(child.clone());
                    return;
                }
                None => return,
            },
            View::Agents { .. } => {
                let Some(agent) = self.visible_agent_ids().get(self.selected).cloned() else {
                    return;
                };
                View::Detail { agent }
            }
            View::Result | View::Detail { .. } => {
                self.expanded = !self.expanded;
                self.scroll = 0;
                self.scroll_limit = None;
                return;
            }
            View::Trace { .. } | View::Logs | View::Approval { .. } => return,
        };
        self.open(next);
    }
    fn open(&mut self, next: View) {
        if self.history.len() == 64 {
            self.history.remove(0);
        }
        self.history.push((
            self.view.clone(),
            self.selected,
            self.progress_cursor.clone(),
        ));
        self.view = next;
        self.advanced.clear_view();
        self.selected = 0;
        self.scroll = 0;
        self.expanded = false;
        self.scroll_limit = None;
        self.remember_progress_selection();
    }
    fn back(&mut self) {
        self.advanced.clear_view();
        if let Some((view, selected, cursor)) = self.history.pop() {
            self.view = view;
            self.selected = selected;
            self.progress_cursor = cursor;
        } else {
            self.view = if self.models.len() > 1 {
                View::Runs
            } else {
                View::Progress
            };
            self.selected = 0;
        }
        self.scroll = 0;
        self.expanded = false;
        self.scroll_limit = None;
        self.reconcile_selection();
    }
    fn stop(&mut self) -> Option<ControlCommand> {
        if !self.writable() {
            return None;
        }
        if matches!(self.view, View::Agents { .. } | View::Detail { .. })
            || self.selected_agent().is_some()
        {
            if let Some(agent) = self.selected_agent()
                && matches!(agent.state, AgentState::Running | AgentState::Queued)
            {
                return Some(ControlCommand::StopAgent {
                    id: agent.id.clone(),
                    generation: agent.generation(),
                });
            }
            self.notice = Some("The agent is not active.".into());
        } else {
            self.confirm_target = self.selected_run_id().map(str::to_owned);
            self.dialog = Dialog::ConfirmStop;
        }
        None
    }
    fn inspect_selected(&mut self) -> Option<ControlCommand> {
        if !self.writable() {
            return None;
        }
        let Some(agent) = self.selected_agent() else {
            self.notice = Some("Select an agent to inspect.".into());
            return None;
        };
        Some(ControlCommand::InspectAgent {
            id: agent.id.clone(),
            generation: agent.generation(),
        })
    }
    /// Translate input without terminal, filesystem, process or network access.
    pub fn handle_key(&mut self, key: KeyEvent) -> Option<ControlCommand> {
        self.command_target = None;
        let previous_notice = self.notice.take();
        if let advanced::KeyResult::Handled(command) = self.extended_key(key) {
            self.reconcile_selection();
            if command.is_some() {
                self.command_target = self.selected_run_id().map(str::to_owned);
            }
            return command;
        }
        let Some(action) = input::action(key) else {
            self.notice = previous_notice;
            return None;
        };
        self.reconcile_selection();
        self.notice = None;
        if action == Action::Quit {
            self.quit = true;
            self.dialog = Dialog::None;
            self.confirm_target = None;
            return None;
        }
        if self.dialog == Dialog::ConfirmStop {
            return self.answer_confirmation(action);
        }
        if self.dialog == Dialog::SaveWorkflow {
            let scope = match action {
                Action::SaveProject => Some(wf_store::Scope::Project),
                Action::SavePersonal => Some(wf_store::Scope::Personal),
                Action::Cancel | Action::Back => None,
                _ => return None,
            };
            self.save_request = self.save_target.take().zip(scope);
            self.dialog = Dialog::None;
            return None;
        }
        let command = self.apply_action(action);
        if command.is_some() {
            self.command_target = self.selected_run_id().map(str::to_owned);
        }
        command
    }
    fn answer_confirmation(&mut self, action: Action) -> Option<ControlCommand> {
        match action {
            Action::Confirm => {
                self.dialog = Dialog::None;
                if let Some(id) = self.confirm_target.take()
                    && self.models.iter().enumerate().any(|(index, model)| {
                        model.run_id == id
                            && model.terminal.is_none()
                            && self.alive.get(index) == Some(&true)
                    })
                {
                    self.command_target = Some(id);
                    return Some(ControlCommand::Stop);
                }
                self.notice = Some("This run no longer has an active runner.".into());
            }
            Action::Cancel | Action::Back => {
                self.dialog = Dialog::None;
                self.confirm_target = None;
            }
            _ => {}
        }
        None
    }
    fn apply_action(&mut self, action: Action) -> Option<ControlCommand> {
        if self.model().is_some_and(|m| m.watcher)
            && matches!(action, Action::Pause | Action::Restart | Action::Save)
        {
            self.notice = Some(
                "Monitor/loop: only stopping is supported; workflows cannot be paused, restarted, or saved.".into(),
            );
            return None;
        }
        match action {
            Action::Up => self.move_selection(false),
            Action::Down => self.move_selection(true),
            Action::ScrollUp if matches!(self.view, View::Detail { .. }) => {
                self.scroll_by(false);
            }
            Action::ScrollDown if matches!(self.view, View::Detail { .. }) => {
                self.scroll_by(true);
            }
            Action::Enter => self.enter(),
            Action::Back
                if self.history.is_empty()
                    && (matches!(self.view, View::Runs)
                        || (matches!(self.view, View::Progress) && self.models.len() == 1)) =>
            {
                self.quit = true;
            }
            Action::Back => self.back(),
            Action::Filter => {
                if matches!(self.view, View::Detail { .. }) {
                    self.back();
                }
                self.filter = self.filter.next();
                if matches!(self.view, View::Progress) {
                    self.reconcile_selection();
                } else {
                    self.selected = 0;
                    if matches!(self.view, View::Agents { .. }) {
                        self.agent_cursor = None;
                    }
                }
            }
            Action::Pause => {
                if self.writable() {
                    return Some(if self.model().is_some_and(|m| m.paused) {
                        ControlCommand::Continue
                    } else {
                        ControlCommand::Pause
                    });
                }
            }
            Action::Stop => return self.stop(),
            Action::Restart => return self.retry(false),
            Action::Inspect => return self.inspect_selected(),
            Action::Steer => self.begin_steer(),
            Action::Save => {
                self.save_target = self.selected_run_id().map(str::to_owned);
                if self.save_target.is_some() {
                    self.dialog = Dialog::SaveWorkflow;
                }
            }
            _ => {}
        }
        None
    }
    #[must_use]
    pub fn render_state(&self) -> RenderState<'_> {
        let mut state = RenderState::new(&self.models, &self.view);
        state.run = self.selected_run_index().unwrap_or(0);
        state.selected = self.selected;
        state.filter = self.filter;
        state.scroll = self.scroll;
        state.expanded = self.expanded;
        state.alive.clone_from(&self.alive);
        state.dialog = self.dialog;
        state.confirm_target = self.confirm_target.as_deref();
        state.notice = self.notice.as_deref();
        state.detail = Some(&self.advanced.detail);
        state.logs = Some(&self.advanced.logs);
        state.result = Some(&self.advanced.result);
        state.input = self.advanced.prompt.as_deref();
        state.search = (!self.advanced.search.folded.is_empty())
            .then_some(self.advanced.search.folded.as_str());
        state.trace = self.advanced.trace.as_ref();
        state.now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|duration| u64::try_from(duration.as_millis()).ok());
        state
    }
}
