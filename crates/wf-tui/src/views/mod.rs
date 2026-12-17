mod agents;
pub(crate) mod approval;
pub(crate) mod detail;
pub(crate) mod logs;
mod progress;
pub(crate) mod result;
mod runs;
use crate::{AgentModel, AgentState, RunModel, theme};
use detail::DetailCache;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
};
use std::{cell::RefCell, sync::Arc, time::Duration};

#[derive(Debug, Default)]
pub(crate) struct TextCache(RefCell<Option<TextCacheEntry>>);

#[derive(Debug)]
struct TextCacheEntry {
    run: String,
    revision: u64,
    width: u16,
    variant: (bool, bool),
    lines: Arc<[Line<'static>]>,
}

impl TextCache {
    fn lines(
        &self,
        run: &str,
        revision: u64,
        width: u16,
        variant: (bool, bool),
        render: impl FnOnce() -> Vec<Line<'static>>,
    ) -> Arc<[Line<'static>]> {
        let mut cached = self.0.borrow_mut();
        if let Some(entry) = cached.as_ref()
            && entry.run == run
            && entry.revision == revision
            && entry.width == width
            && entry.variant == variant
        {
            return Arc::clone(&entry.lines);
        }
        let lines = Arc::from(render());
        *cached = Some(TextCacheEntry {
            run: run.into(),
            revision,
            width,
            variant,
            lines: Arc::clone(&lines),
        });
        lines
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgressRow {
    Phase(String),
    Child(String),
    Agent(String),
}

pub(crate) fn progress_rows(model: &RunModel, filter: AgentFilter) -> Vec<ProgressRow> {
    let mut rows = vec![];
    for phase in &model.phases {
        if phase.starts_with("▸ ")
            && model
                .agents
                .values()
                .any(|agent| agent.phase == *phase && agent.spec.workflow_child.is_some())
        {
            continue;
        }
        rows.push(ProgressRow::Phase(phase.clone()));
        rows.extend(
            model
                .agent_order
                .iter()
                .filter(|id| {
                    model.agents.get(*id).is_some_and(|agent| {
                        agent.phase == *phase
                            && agent.spec.workflow_child.is_none()
                            && filter.matches(agent)
                    })
                })
                .cloned()
                .map(ProgressRow::Agent),
        );
    }
    child_rows(model, &mut rows, filter, None, 0);
    rows
}

fn child_rows(
    model: &RunModel,
    rows: &mut Vec<ProgressRow>,
    filter: AgentFilter,
    parent: Option<&str>,
    depth: usize,
) {
    if depth >= 4 {
        return;
    }
    for child in model
        .children
        .iter()
        .filter(|child| child.parent.as_deref() == parent)
    {
        rows.push(ProgressRow::Child(child.id.clone()));
        if model.collapsed_children.contains(&child.id) {
            continue;
        }
        rows.extend(
            model
                .agent_order
                .iter()
                .filter(|id| {
                    model.agents.get(*id).is_some_and(|agent| {
                        agent.spec.workflow_child.as_deref() == Some(&child.id)
                            && filter.matches(agent)
                    })
                })
                .cloned()
                .map(ProgressRow::Agent),
        );
        child_rows(model, rows, filter, Some(&child.id), depth + 1);
    }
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
    Logs,
    Result,
    Trace {
        agent: String,
    },
    Approval {
        request: String,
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
    RetryOptions,
    ConfirmRetry,
    SteerAgent,
}
#[derive(Debug)]
pub struct TracePage {
    pub offset: u64,
    pub next: Option<u64>,
    pub text: String,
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
    pub now_ms: Option<u64>,
    pub trace: Option<&'a TracePage>,
    pub(crate) detail: Option<&'a DetailCache>,
    pub(crate) logs: Option<&'a TextCache>,
    pub(crate) result: Option<&'a TextCache>,
    pub(crate) input: Option<&'a str>,
    pub(crate) search: Option<&'a str>,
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
            now_ms: None,
            trace: None,
            detail: None,
            logs: None,
            result: None,
            input: None,
            search: None,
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
pub(crate) const fn footer_height(width: u16, height: u16) -> u16 {
    if height >= 9 && width >= 60 { 3 } else { 1 }
}
pub(crate) fn wrap_text(text: &str, width: u16) -> Vec<Line<'static>> {
    let options = textwrap::Options::new(usize::from(width.max(1)))
        .break_words(true)
        .wrap_algorithm(textwrap::WrapAlgorithm::FirstFit)
        .word_separator(textwrap::WordSeparator::AsciiSpace)
        .word_splitter(textwrap::WordSplitter::NoHyphenation);
    text.lines()
        .flat_map(|line| {
            let rows = textwrap::wrap(line, &options);
            if rows.is_empty() {
                vec![Line::raw("")]
            } else {
                rows.into_iter()
                    .map(|line| Line::raw(line.into_owned()))
                    .collect()
            }
        })
        .collect()
}

pub(crate) fn text_view(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &RenderState<'_>,
    title: String,
    lines: &[Line<'static>],
    first_style: Option<Style>,
) {
    let block = Block::default().borders(Borders::ALL).title(title);
    let inner = block.inner(area);
    let start = state
        .scroll
        .min(lines.len().saturating_sub(usize::from(inner.height)));
    let end = (start + usize::from(inner.height)).min(lines.len());
    let mut visible = lines[start..end].to_vec();
    if start == 0
        && let (Some(style), Some(first)) = (first_style, visible.first_mut())
    {
        first.style = style;
    }
    if let Some(term) = state.search {
        for line in &mut visible {
            if line.to_string().to_lowercase().contains(term) {
                line.style = line.style.add_modifier(Modifier::REVERSED);
            }
        }
    }
    frame.render_widget(Paragraph::new(visible).block(block), area);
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
    let usage = model.usage();
    let unknown = if model.previous_unknown_usage > 0
        || model
            .agents
            .values()
            .any(|agent| !agent.reused && !agent.usage_known && agent.pending_usage.is_none())
    {
        " + ?"
    } else {
        ""
    };
    let running = model
        .agents
        .values()
        .filter(|agent| agent.state == AgentState::Running)
        .count();
    let done = model
        .agents
        .values()
        .filter(|agent| {
            matches!(
                agent.state,
                AgentState::Completed | AgentState::Failed | AgentState::Stopped
            )
        })
        .count();
    let slots = model
        .max_concurrent
        .map_or_else(|| "?".into(), |slots| slots.to_string());
    let elapsed = state
        .elapsed
        .map_or_else(|| "time ?".into(), |d| theme::duration(d.as_secs()));
    let tokens = format!(
        "{} fresh · {} cached · {} out{unknown}",
        theme::compact(usage.uncached_input()),
        theme::compact(usage.cached_input),
        theme::compact(usage.output)
    );
    let warnings = match model.distinct_limits().len() {
        0 => String::new(),
        1 => " · ! 1 warning".into(),
        n => format!(" · ! {n} warnings"),
    };
    let approvals = if model.approvals.is_empty() {
        String::new()
    } else {
        format!(
            " · ! {} approval{}",
            model.approvals.len(),
            if model.approvals.len() == 1 { "" } else { "s" }
        )
    };
    vec![
        Line::styled(
            format!("{tag}{readonly} · {}{approvals}", theme::line(&model.name)),
            theme::style(color, state.monochrome),
        ),
        Line::raw(if model.agents.is_empty() {
            format!("{elapsed} · {running}/{slots} slots{warnings}")
        } else {
            format!(
                "{elapsed} · {running}/{slots} slots · {done}/{} done{warnings}",
                model.agents.len()
            )
        }),
        Line::raw(tokens),
    ]
}
fn footer(state: &RenderState<'_>, view: &View, width: u16, compact: bool) -> String {
    if let Some(input) = state.input {
        return theme::safe(input);
    }
    if state.dialog == Dialog::ConfirmRetry {
        return "Stop this run and resume from the selected agent?\ny confirm · n/Esc cancel"
            .into();
    }
    if state.dialog == Dialog::SaveWorkflow {
        return "Save: 1 project · 2 personal · Esc cancel".into();
    }
    if state.dialog == Dialog::SteerAgent {
        return "Steer: type message · Enter send · Esc cancel".into();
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
        let name = theme::clipped(&name, usize::from(width).saturating_sub(6));
        return format!("Stop {name}?\ny confirm · n/Esc cancel · q close panel");
    }
    if let Some(notice) = state.notice {
        return theme::line(notice);
    }
    if compact {
        return "↑↓ move  q quit  ↵ open".into();
    }
    let first = match view {
        View::Detail { .. } => "j/k scroll  Enter expand  t trace  / search  c copy",
        View::Logs | View::Result | View::Trace { .. } | View::Approval { .. } => {
            "j/k scroll  PgUp/PgDn page  / search  n/N match"
        }
        _ => "↑↓ move  Enter/→ open  Esc/← back  f filter",
    };
    format!(
        "{first}\np pause  x stop  r restart  s save  q close panel  i inspect\nl logs  o result  R model/effort  c copy  m steer"
    )
}
pub fn render(frame: &mut Frame<'_>, state: &RenderState<'_>) {
    let area = frame.area();
    if area.is_empty() {
        return;
    }
    frame.render_widget(Clear, area);
    let footer_height = footer_height(area.width, area.height);
    let header_height = if area.height >= 14 { 3 } else { 2 };
    let layout = Layout::vertical([
        Constraint::Length(header_height),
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
        let body = if matches!(effective, View::Approval { .. }) {
            layout[1]
        } else {
            approval::render(frame, layout[1], model, state.read_only())
        };
        match effective {
            View::Runs => runs::render(frame, body, state),
            View::Progress => progress::render(frame, body, state, model),
            View::Agents { phase } => agents::render(frame, body, state, model, phase),
            View::Detail { agent } => detail::render(frame, body, state, model, agent),
            View::Logs => logs::render(frame, body, state, model),
            View::Result => result::render(frame, body, state, model),
            View::Trace { .. } => render_trace(frame, body, state),
            View::Approval { request } => approval::inspect(frame, body, state, model, request),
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

fn render_trace(frame: &mut Frame<'_>, area: Rect, state: &RenderState<'_>) {
    let (title, text) = state.trace.map_or_else(
        || ("Full trace".into(), "Loading trace"),
        |page| {
            (
                format!(
                    "Full trace · byte {}{}",
                    page.offset,
                    if page.next.is_some() {
                        " · PgDn next page"
                    } else {
                        ""
                    }
                ),
                page.text.as_str(),
            )
        },
    );
    text_view(
        frame,
        area,
        state,
        title,
        &wrap_text(&theme::safe(text), area.width.saturating_sub(2)),
        None,
    );
}
