mod agents;
mod detail;
mod progress;
mod runs;
use crate::{AgentModel, AgentState, RunModel, theme};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgressRow {
    Phase(String),
    Agent(String),
}

pub(crate) fn progress_rows(model: &RunModel, filter: AgentFilter) -> Vec<ProgressRow> {
    let mut rows = vec![];
    for phase in &model.phases {
        rows.push(ProgressRow::Phase(phase.clone()));
        rows.extend(
            model
                .agent_order
                .iter()
                .filter(|id| {
                    model
                        .agents
                        .get(*id)
                        .is_some_and(|agent| agent.phase == *phase && filter.matches(agent))
                })
                .cloned()
                .map(ProgressRow::Agent),
        );
    }
    rows
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum View {
    #[default]
    Runs,
    Progress,
    Agents {
        phase: String,
    },
    Detail {
        agent: String,
    },
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum AgentFilter {
    #[default]
    All,
    Running,
    Completed,
    Failed,
    Stopped,
}
impl AgentFilter {
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::All => Self::Running,
            Self::Running => Self::Completed,
            Self::Completed => Self::Failed,
            Self::Failed => Self::Stopped,
            Self::Stopped => Self::All,
        }
    }
    #[must_use]
    pub fn matches_run(self, model: &RunModel, alive: bool) -> bool {
        use wf_core::RunStatus;
        match self {
            Self::All => true,
            Self::Running => model.terminal.is_none() && (!model.started || alive),
            Self::Completed => matches!(model.terminal, Some(RunStatus::Completed)),
            Self::Failed => {
                matches!(
                    model.terminal,
                    Some(RunStatus::Failed { .. } | RunStatus::Interrupted)
                ) || (model.started && model.terminal.is_none() && !alive)
            }
            Self::Stopped => matches!(model.terminal, Some(RunStatus::Stopped)),
        }
    }
    #[must_use]
    pub fn matches(self, agent: &AgentModel) -> bool {
        match self {
            Self::All => true,
            Self::Running => matches!(agent.state, AgentState::Running | AgentState::Queued),
            Self::Completed => agent.state == AgentState::Completed,
            Self::Failed => agent.state == AgentState::Failed,
            Self::Stopped => agent.state == AgentState::Stopped,
        }
    }
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
        }
    }
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Dialog {
    #[default]
    None,
    ConfirmStop,
    SaveWorkflow,
}
#[derive(Debug)]
pub struct RenderState<'a> {
    pub models: &'a [RunModel],
    pub view: &'a View,
    pub run: usize,
    pub selected: usize,
    pub filter: AgentFilter,
    pub scroll: usize,
    pub expanded: bool,
    pub alive: Vec<bool>,
    pub dialog: Dialog,
    pub confirm_target: Option<&'a str>,
    pub notice: Option<&'a str>,
    pub monochrome: bool,
    pub elapsed: Option<Duration>,
}
impl<'a> RenderState<'a> {
    #[must_use]
    pub const fn new(models: &'a [RunModel], view: &'a View) -> Self {
        Self {
            models,
            view,
            run: 0,
            selected: 0,
            filter: AgentFilter::All,
            scroll: 0,
            expanded: false,
            alive: Vec::new(),
            dialog: Dialog::None,
            confirm_target: None,
            notice: None,
            monochrome: false,
            elapsed: None,
        }
    }
}
impl RenderState<'_> {
    #[must_use]
    pub fn read_only(&self) -> bool {
        if matches!(self.view, View::Runs) && self.models.len() > 1 {
            return !self
                .run_indices()
                .get(self.selected)
                .and_then(|index| self.alive.get(*index))
                .copied()
                .unwrap_or(false);
        }
        !self.alive.get(self.run).copied().unwrap_or(false)
    }
    pub(crate) fn run_indices(&self) -> Vec<usize> {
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
    pub(crate) fn tag(&self, index: usize, model: &RunModel) -> (&'static str, Color) {
        if model.started
            && model.terminal.is_none()
            && !self.alive.get(index).copied().unwrap_or(false)
        {
            ("✗ interrupted", Color::Red)
        } else {
            theme::run_tag(model)
        }
    }
}
pub(crate) fn detail_scroll_limit(
    agent: &AgentModel,
    expanded: bool,
    width: u16,
    height: u16,
) -> usize {
    detail::max_scroll(agent, expanded, width, height)
}
pub(crate) fn list(
    frame: &mut Frame<'_>,
    area: Rect,
    items: Vec<ListItem<'static>>,
    selected: usize,
    title: String,
    mono: bool,
) {
    if area.is_empty() {
        return;
    }
    let mut state = ListState::default();
    if !items.is_empty() {
        state.select(Some(selected.min(items.len() - 1)));
    }
    let highlight = if mono {
        Style::default()
    } else {
        Style::default().bg(Color::DarkGray)
    }
    .add_modifier(Modifier::BOLD);
    let widget = List::new(items)
        .block(Block::default().borders(Borders::ALL).title(title))
        .highlight_symbol("› ")
        .highlight_style(highlight);
    frame.render_stateful_widget(widget, area, &mut state);
}
fn header(model: &RunModel, state: &RenderState<'_>) -> Vec<Line<'static>> {
    let (tag, color) = state.tag(state.run, model);
    let readonly = if state.read_only() {
        if model.terminal.is_some() {
            " · archived"
        } else {
            " · no live runner"
        }
    } else {
        ""
    };
    let usage = if model.agents.values().all(|agent| agent.usage_known) {
        format!("{} tokens", model.tokens())
    } else {
        format!("{} known tokens + ?", model.tokens())
    };
    let elapsed = state.elapsed.map_or_else(
        || "time ?".into(),
        |d| format!("{:02}:{:02}", d.as_secs() / 60, d.as_secs() % 60),
    );
    let warnings = match model.distinct_limits().len() {
        0 => String::new(),
        1 => " · ! 1 warning".into(),
        n => format!(" · ! {n} warnings"),
    };
    vec![
        Line::styled(
            format!("{tag}{readonly} · {}", theme::line(&model.name)),
            theme::style(color, state.monochrome),
        ),
        Line::raw(format!("{usage} · {elapsed}{warnings}")),
    ]
}
fn footer(state: &RenderState<'_>, view: &View, width: u16, compact: bool) -> String {
    if state.dialog == Dialog::SaveWorkflow {
        return "Save: 1 project · 2 personal · Esc cancel".into();
    }
    if state.dialog == Dialog::ConfirmStop {
        if compact {
            return "Stop? y/n · q quit".into();
        }
        let name = state
            .models
            .iter()
            .find(|m| Some(m.run_id.as_str()) == state.confirm_target)
            .map_or("this run", |m| m.name.as_str());
        let name = theme::line(name);
        if compact {
            let suffix = "? y/n";
            let name = theme::clipped(&name, usize::from(width).saturating_sub(5 + suffix.len()));
            return format!("Stop {name}{suffix}");
        }
        let name = theme::clipped(&name, usize::from(width).saturating_sub(6));
        return format!("Stop {name}?\ny confirm · n/Esc cancel · q close panel");
    }
    if let Some(notice) = state.notice {
        return theme::line(notice);
    }
    if compact {
        return "↑↓ move  q quit  ↵ open".into();
    }
    let first = if matches!(view, View::Detail { .. }) {
        "j/k scroll  Enter expand  Esc back  f filter"
    } else {
        "↑↓ move  Enter/→ open  Esc/← back  f filter"
    };
    format!("{first}\np pause  x stop  r restart  s save  q close panel")
}
pub fn render(frame: &mut Frame<'_>, state: &RenderState<'_>) {
    let area = frame.area();
    if area.is_empty() {
        return;
    }
    frame.render_widget(Clear, area);
    let footer_height = if area.height > 5 && area.width >= 60 {
        2
    } else {
        1
    };
    let layout = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(0),
        Constraint::Length(footer_height),
    ])
    .split(area);
    let effective = if matches!(state.view, View::Runs) && state.models.len() == 1 {
        &View::Progress
    } else {
        state.view
    };
    if let Some(model) = state.models.get(state.run) {
        let heading = if matches!(effective, View::Runs) {
            vec![
                Line::raw(format!("Runs ({})", state.models.len())),
                Line::raw(if state.run_indices().is_empty() {
                    "No matches"
                } else if state.read_only() {
                    if model.terminal.is_some() {
                        "Selected: archived"
                    } else {
                        "Selected: no live runner"
                    }
                } else {
                    "Selected: controls active"
                }),
            ]
        } else {
            header(model, state)
        };
        frame.render_widget(Paragraph::new(heading), layout[0]);
        match effective {
            View::Runs => runs::render(frame, layout[1], state),
            View::Progress => progress::render(frame, layout[1], state, model),
            View::Agents { phase } => agents::render(frame, layout[1], state, model, phase),
            View::Detail { agent } => detail::render(frame, layout[1], state, model, agent),
        }
    } else {
        frame.render_widget(Paragraph::new("No runs. Waiting for events…"), layout[1]);
    }
    frame.render_widget(
        Paragraph::new(footer(
            state,
            effective,
            area.width,
            area.width < 60 || footer_height == 1,
        ))
        .wrap(Wrap { trim: false }),
        layout[2],
    );
}
