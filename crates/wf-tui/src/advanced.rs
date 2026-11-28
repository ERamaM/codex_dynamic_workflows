use super::App;
use crate::{
    AgentState, Dialog, ProgressRow, TracePage, View, theme,
    views::{self, TextCache, detail::DetailCache},
};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::text::Line;
use std::sync::Arc;
use wf_core::{AgentOutcome, ApprovalDecision, ControlCommand, ModelDefaults};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryRequest {
    pub run_id: String,
    pub agent_id: String,
    pub live: bool,
    pub overrides: ModelDefaults,
}

#[derive(Debug)]
pub(super) struct State {
    pub(super) dimensions: (u16, u16),
    pub(super) detail: DetailCache,
    pub(super) logs: TextCache,
    pub(super) result: TextCache,
    pub(super) prompt: Option<String>,
    pub(super) search: Search,
    pub(super) trace: Option<TracePage>,
    offset: u64,
    history: Vec<u64>,
    retry_target: Option<RetryRequest>,
    retry_ready: Option<RetryRequest>,
    model: String,
    effort: usize,
    copy: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            dimensions: (80, 24),
            detail: DetailCache::default(),
            logs: TextCache::default(),
            result: TextCache::default(),
            prompt: None,
            search: Search::default(),
            trace: None,
            offset: 0,
            history: vec![],
            retry_target: None,
            retry_ready: None,
            model: String::new(),
            effort: 0,
            copy: None,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Search {
    editing: bool,
    query: String,
    pub(super) folded: String,
    hit: Option<usize>,
}

impl State {
    pub(super) fn clear_view(&mut self) {
        self.search = Search::default();
        self.prompt = None;
        self.trace = None;
        self.offset = 0;
        self.history.clear();
    }
}

pub(super) enum KeyResult {
    Unhandled,
    Handled(Option<ControlCommand>),
}

const EFFORTS: &[&str] = &[
    "default", "none", "minimal", "low", "medium", "high", "xhigh", "max",
];

#[cfg(test)]
#[test]
fn logs_and_result_views_cache_wrapped_lines_between_idle_ticks() {
    use wf_core::{RunEvent, RunStatus};
    let mut run = crate::RunModel::default();
    run.apply(&RunEvent::Log {
        message: "a wrapped log".into(),
    });
    run.apply(&RunEvent::RunFinished {
        status: RunStatus::Completed,
        result: Some(serde_json::json!({"result":[1,2,3]})),
    });
    let mut app = App::new(vec![run]);
    for view in [View::Logs, View::Result] {
        app.view = view;
        let before = app.text_rows();
        app.set_viewport(80, 24);
        let after = app.text_rows();
        assert!(
            matches!((before, after), (Some(before), Some(after)) if Arc::ptr_eq(&before, &after))
        );
    }
    let before = app.text_rows();
    app.set_viewport(83, 24);
    assert!(
        matches!((before, app.text_rows()), (Some(before), Some(after)) if !Arc::ptr_eq(&before, &after))
    );
}

impl App {
    pub fn take_retry_request(&mut self) -> Option<RetryRequest> {
        self.advanced.retry_ready.take()
    }

    pub fn take_copy_request(&mut self) -> Option<String> {
        self.advanced.copy.take()
    }

    #[must_use]
    pub fn trace_request(&self) -> Option<(&str, u64)> {
        let View::Trace { agent } = &self.view else {
            return None;
        };
        self.advanced
            .trace
            .is_none()
            .then_some((agent.as_str(), self.advanced.offset))
    }

    pub fn set_trace_page(&mut self, page: TracePage) {
        if self
            .trace_request()
            .is_some_and(|(_, offset)| page.offset == offset)
        {
            self.advanced.trace = Some(page);
        }
    }

    pub(super) fn extended_key(&mut self, key: KeyEvent) -> KeyResult {
        if key.kind == KeyEventKind::Release
            || key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return KeyResult::Unhandled;
        }
        if key.kind == KeyEventKind::Repeat
            && matches!(
                key.code,
                KeyCode::Char('a' | 'A' | 'd' | 'D' | 'R' | 'c' | 'C')
            )
            && !self.advanced.search.editing
            && self.dialog != Dialog::RetryOptions
        {
            return KeyResult::Handled(None);
        }
        if self.dialog == Dialog::RetryOptions {
            return KeyResult::Handled(self.retry_options(key.code));
        }
        if self.dialog == Dialog::ConfirmRetry {
            if matches!(
                key.code,
                KeyCode::Char('y' | 'Y' | 'n' | 'N') | KeyCode::Esc
            ) {
                let retry = self.advanced.retry_target.take();
                self.dialog = Dialog::None;
                if matches!(key.code, KeyCode::Char('y' | 'Y')) {
                    self.advanced.retry_ready = retry;
                }
            }
            return KeyResult::Handled(None);
        }
        if self.dialog != Dialog::None {
            return KeyResult::Unhandled;
        }
        if self.advanced.search.editing {
            self.edit_search(key.code);
            return KeyResult::Handled(None);
        }
        match key.code {
            KeyCode::Char('l' | 'L' | 'o' | 'O') => self.open_inspector(key.code),
            KeyCode::Char('t' | 'T') if matches!(self.view, View::Detail { .. }) => {
                if let View::Detail { agent } = &self.view {
                    self.open(View::Trace {
                        agent: agent.clone(),
                    });
                }
            }
            KeyCode::Char(' ') if matches!(self.view, View::Progress) => {
                if let Some(ProgressRow::Child(id)) = self.progress_rows().get(self.selected) {
                    self.toggle_child(id.clone());
                }
            }
            KeyCode::Char('/') if self.searchable() => self.begin_search(),
            KeyCode::Char('n' | 'N') if !self.advanced.search.folded.is_empty() => {
                self.find(key.code == KeyCode::Char('N'), true);
            }
            KeyCode::Char('j' | 'J' | 'k' | 'K') => {
                self.move_selection(matches!(key.code, KeyCode::Char('j' | 'J')));
            }
            KeyCode::PageDown | KeyCode::PageUp | KeyCode::Char('g' | 'G') => {
                self.move_page(key.code);
            }
            KeyCode::Char('R') => return KeyResult::Handled(self.retry(true)),
            KeyCode::Char('c' | 'C') => self.copy_selected(key.code == KeyCode::Char('C')),
            KeyCode::Char('a' | 'A' | 'd' | 'D') => {
                return KeyResult::Handled(self.approval(key.code));
            }
            _ => return KeyResult::Unhandled,
        }
        KeyResult::Handled(None)
    }

    fn open_inspector(&mut self, code: KeyCode) {
        let Some(index) = self.selected_run_index() else {
            return;
        };
        self.run = index;
        let view = if matches!(code, KeyCode::Char('l' | 'L')) {
            View::Logs
        } else {
            View::Result
        };
        if self.view != view {
            self.notice = None;
            self.open(view);
        }
    }

    pub(super) fn toggle_child(&mut self, id: String) {
        if let Some(index) = self.selected_run_index() {
            let collapsed = &mut self.models[index].collapsed_children;
            if !collapsed.remove(&id) {
                collapsed.insert(id);
            }
            self.reconcile_selection();
        }
    }

    fn approval(&mut self, key: KeyCode) -> Option<ControlCommand> {
        if self.read_only() {
            return None;
        }
        let (width, height) = self.advanced.dimensions;
        let header = if height >= 14 { 3 } else { 2 };
        let body = height.saturating_sub(header + views::footer_height(width, height));
        if body < 7 {
            self.notice = Some("Enlarge the panel to see approval actions.".into());
            return None;
        }
        let model = self.model()?;
        let approval = if let View::Approval { request } = &self.view {
            model.approvals.get(request)?
        } else {
            model.approvals.values().next()?
        };
        if !matches!(key, KeyCode::Char('d' | 'D')) {
            if matches!(self.view, View::Approval { .. }) {
                let last = self.text_rows()?.len().saturating_sub(self.visible_lines());
                if self.scroll < last {
                    self.notice = Some("Scroll to the end of the command before approving.".into());
                    return None;
                }
            } else if !views::approval::can_read(width, body, &approval.summary) {
                let request = approval.id.clone();
                self.run = self.selected_run_index()?;
                self.open(View::Approval { request });
                return None;
            }
        }
        let decision = match key {
            KeyCode::Char('a') => ApprovalDecision::ApproveOnce,
            KeyCode::Char('A') if approval.allow_for_agent => ApprovalDecision::ApproveForAgent,
            KeyCode::Char('d' | 'D') => ApprovalDecision::Deny { reason: None },
            _ => return None,
        };
        Some(ControlCommand::RespondApproval {
            request_id: approval.id.clone(),
            decision,
        })
    }

    pub(super) fn retry(&mut self, options: bool) -> Option<ControlCommand> {
        let Some(agent) = self.selected_agent() else {
            self.notice = Some("Select an agent to retry.".into());
            return None;
        };
        let id = agent.id.clone();
        let state = agent.state;
        if !matches!(
            state,
            AgentState::Running | AgentState::Failed | AgentState::Stopped
        ) || state == AgentState::Running && self.read_only()
        {
            self.notice = Some("Retry is available on active, failed or stopped agents.".into());
            return None;
        }
        let retry = RetryRequest {
            run_id: self.selected_run_id()?.into(),
            agent_id: id,
            live: !self.read_only(),
            overrides: ModelDefaults::default(),
        };
        self.advanced.retry_target = Some(retry);
        if options {
            self.advanced.model.clear();
            self.advanced.effort = 0;
            self.dialog = Dialog::RetryOptions;
            self.retry_prompt();
            None
        } else {
            self.submit_retry()
        }
    }

    fn retry_prompt(&mut self) {
        self.advanced.prompt = Some(format!(
            "Model: {} · Effort: {}\nType model slug · ↑↓ effort · Enter retry · Esc cancel",
            if self.advanced.model.is_empty() {
                "default"
            } else {
                &self.advanced.model
            },
            EFFORTS[self.advanced.effort]
        ));
    }

    fn retry_options(&mut self, key: KeyCode) -> Option<ControlCommand> {
        match key {
            KeyCode::Esc => {
                self.dialog = Dialog::None;
                self.advanced.retry_target = None;
                self.advanced.prompt = None;
                return None;
            }
            KeyCode::Enter => {
                let options = self.advanced.retry_target.as_mut()?;
                options.overrides.model =
                    (!self.advanced.model.is_empty()).then(|| self.advanced.model.clone());
                options.overrides.effort =
                    (self.advanced.effort != 0).then(|| EFFORTS[self.advanced.effort].into());
                self.advanced.prompt = None;
                return self.submit_retry();
            }
            KeyCode::Backspace => {
                self.advanced.model.pop();
            }
            KeyCode::Down | KeyCode::Tab => {
                self.advanced.effort = (self.advanced.effort + 1) % EFFORTS.len();
            }
            KeyCode::Up | KeyCode::BackTab => {
                self.advanced.effort = self
                    .advanced
                    .effort
                    .checked_sub(1)
                    .unwrap_or(EFFORTS.len() - 1);
            }
            KeyCode::Char(ch)
                if self.advanced.model.len() < 128
                    && (ch.is_ascii_alphanumeric()
                        || matches!(ch, '-' | '_' | '.' | '/' | ':')) =>
            {
                self.advanced.model.push(ch);
            }
            _ => {}
        }
        self.retry_prompt();
        None
    }

    fn submit_retry(&mut self) -> Option<ControlCommand> {
        self.dialog = Dialog::None;
        let request = self.advanced.retry_target.take()?;
        if Some(request.run_id.as_str()) != self.selected_run_id() {
            return None;
        }
        let state = self.model()?.agents.get(&request.agent_id)?.state;
        if state == AgentState::Running && !self.read_only() {
            return Some(ControlCommand::RestartAgent {
                id: request.agent_id,
                model_override: request.overrides.model,
                effort_override: request.overrides.effort,
            });
        }
        if matches!(state, AgentState::Failed | AgentState::Stopped) {
            if request.live && !self.read_only() {
                self.advanced.retry_target = Some(request);
                self.dialog = Dialog::ConfirmRetry;
            } else {
                self.advanced.retry_ready = Some(request);
            }
        }
        None
    }

    fn copy_selected(&mut self, prompt: bool) {
        self.advanced.copy = match self.view {
            View::Result => self.model().and_then(views::result::result_text),
            View::Logs => self.text_rows().map(|rows| {
                rows.iter()
                    .skip(self.scroll)
                    .take(self.visible_lines())
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\n")
            }),
            View::Approval { ref request } => self
                .model()
                .and_then(|model| model.approvals.get(request))
                .map(|approval| approval.summary.clone()),
            View::Trace { .. } => self.advanced.trace.as_ref().map(|page| page.text.clone()),
            _ => self.selected_agent().map(|agent| {
                if let (false, Some(AgentOutcome::Completed { text, value, .. })) =
                    (prompt, &agent.outcome)
                {
                    value
                        .as_ref()
                        .and_then(|value| serde_json::to_string_pretty(value).ok())
                        .unwrap_or_else(|| text.clone())
                } else {
                    agent.spec.prompt.clone()
                }
            }),
        };
        if self.advanced.copy.is_none() {
            self.notice = Some("Nothing to copy from this view.".into());
        }
    }

    fn searchable(&self) -> bool {
        matches!(
            self.view,
            View::Agents { .. }
                | View::Progress
                | View::Detail { .. }
                | View::Logs
                | View::Result
                | View::Trace { .. }
        )
    }

    fn begin_search(&mut self) {
        if self.view == View::Result {
            self.expanded = true;
        }
        self.advanced.search.editing = true;
        self.search_prompt();
    }

    fn search_prompt(&mut self) {
        let search = &self.advanced.search;
        let status = if !search.folded.is_empty() && search.hit.is_none() {
            " · No matches"
        } else {
            ""
        };
        self.advanced.prompt = Some(format!(
            "/{}{status}\nEnter done · Esc clear · n/N next/previous",
            search.query
        ));
    }

    fn edit_search(&mut self, key: KeyCode) {
        match key {
            KeyCode::Esc => {
                self.advanced.search = Search::default();
                self.advanced.prompt = None;
                return;
            }
            KeyCode::Enter => {
                self.advanced.search.editing = false;
                self.advanced.prompt = None;
                return;
            }
            KeyCode::Backspace => {
                self.advanced.search.query.pop();
            }
            KeyCode::Char(ch)
                if !ch.is_control() && self.advanced.search.query.len() + ch.len_utf8() <= 160 =>
            {
                self.advanced.search.query.push(ch);
            }
            _ => {}
        }
        self.advanced.search.folded = self.advanced.search.query.to_lowercase();
        self.advanced.search.hit = None;
        self.find(false, false);
        self.search_prompt();
    }

    fn find(&mut self, reverse: bool, advance: bool) {
        let search = &self.advanced.search;
        if search.folded.is_empty() {
            return;
        }
        let rows = self.text_rows();
        let text = rows.is_some();
        let labels: Vec<String> = if let Some(rows) = rows {
            rows.iter().map(ToString::to_string).collect()
        } else {
            self.list_labels()
        };
        let length = labels.len();
        if length == 0 {
            return;
        }
        let start = if advance && let Some(hit) = search.hit {
            if reverse {
                hit.checked_sub(1).unwrap_or(length - 1)
            } else {
                (hit + 1) % length
            }
        } else if reverse {
            length - 1
        } else {
            0
        };
        let index = (0..length)
            .map(|step| {
                if reverse {
                    (start + length - step) % length
                } else {
                    (start + step) % length
                }
            })
            .find(|index| labels[*index].to_lowercase().contains(&search.folded));
        self.advanced.search.hit = index;
        if let Some(index) = index {
            if text {
                self.scroll = index.min(length.saturating_sub(self.visible_lines()));
            } else {
                self.selected = index;
                self.remember_progress_selection();
            }
            self.notice = None;
        } else {
            self.notice = Some(format!("No matches for {}", self.advanced.search.query));
        }
    }

    fn list_labels(&self) -> Vec<String> {
        let Some(model) = self.model() else {
            return vec![];
        };
        if self.view == View::Progress {
            return self
                .progress_rows()
                .into_iter()
                .map(|row| match row {
                    ProgressRow::Phase(name) => name,
                    ProgressRow::Child(id) => model
                        .children
                        .iter()
                        .find(|child| child.id == id)
                        .map_or(id, |child| child.name.clone()),
                    ProgressRow::Agent(id) => model
                        .agents
                        .get(&id)
                        .map_or(id, |agent| agent.label().to_owned()),
                })
                .collect();
        }
        self.visible_agent_ids()
            .into_iter()
            .map(|id| {
                model
                    .agents
                    .get(&id)
                    .map_or(id, |agent| agent.label().to_owned())
            })
            .collect()
    }

    pub(super) fn visible_lines(&self) -> usize {
        let (width, height) = self.advanced.dimensions;
        let header = if height >= 14 { 3 } else { 2 };
        let content = height.saturating_sub(header + views::footer_height(width, height));
        let banner = self
            .model()
            .is_some_and(|model| !model.approvals.is_empty())
            && !self.read_only()
            && !matches!(self.view, View::Approval { .. })
            && content >= 7;
        usize::from(content.saturating_sub(2 + if banner { (content / 2).clamp(4, 7) } else { 0 }))
            .max(1)
    }

    pub(super) fn text_rows(&self) -> Option<Arc<[Line<'static>]>> {
        let width = self.advanced.dimensions.0.saturating_sub(2);
        let model = self.model()?;
        match &self.view {
            View::Detail { agent } => model.agents.get(agent).map(|agent| {
                self.advanced
                    .detail
                    .lines(&model.run_id, agent, self.expanded, width)
            }),
            View::Approval { request } => {
                Some(views::approval::lines(model, request, width).into())
            }
            View::Logs => Some(views::logs::cached(model, width, Some(&self.advanced.logs))),
            View::Result => Some(views::result::cached(
                model,
                width,
                self.expanded,
                Some(&self.advanced.result),
            )),
            View::Trace { .. } => self
                .advanced
                .trace
                .as_ref()
                .map(|page| views::wrap_text(&theme::safe(&page.text), width).into()),
            _ => None,
        }
    }

    fn move_page(&mut self, code: KeyCode) {
        if let Some(rows) = self.text_rows() {
            let amount = self.visible_lines();
            let end = rows.len().saturating_sub(amount);
            if self.move_trace_page(code, end) {
                return;
            }
            self.scroll = match code {
                KeyCode::PageDown => self.scroll.saturating_add(amount).min(end),
                KeyCode::PageUp => self.scroll.saturating_sub(amount),
                KeyCode::Char('g') => 0,
                _ => end,
            };
        } else {
            match code {
                KeyCode::PageDown => {
                    self.selected = self.selected.saturating_add(self.visible_lines());
                }
                KeyCode::PageUp => {
                    self.selected = self.selected.saturating_sub(self.visible_lines());
                }
                KeyCode::Char('g') => self.selected = 0,
                _ => self.selected = usize::MAX,
            }
            self.reconcile_selection();
            self.remember_progress_selection();
        }
    }

    fn move_trace_page(&mut self, key: KeyCode, end: usize) -> bool {
        let Some(page) = &self.advanced.trace else {
            return false;
        };
        let offset = match key {
            KeyCode::PageDown if self.scroll >= end => {
                let Some(next) = page.next else { return false };
                if self.advanced.history.len() >= 64 {
                    self.advanced.history.remove(0);
                }
                self.advanced.history.push(page.offset);
                next
            }
            KeyCode::PageUp if self.scroll == 0 => {
                let Some(previous) = self.advanced.history.pop() else {
                    return false;
                };
                previous
            }
            _ => return false,
        };
        self.advanced.offset = offset;
        self.advanced.trace = None;
        self.advanced.search.hit = None;
        self.scroll = 0;
        self.scroll_limit = None;
        true
    }
}
