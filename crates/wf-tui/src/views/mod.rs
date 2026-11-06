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
            Self::All => "todos",
            Self::Running => "activos",
            Self::Completed => "terminados",
            Self::Failed => "fallidos",
            Self::Stopped => "detenidos",
        }
    }
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Dialog {
    #[default]
    None,
    ConfirmStop,
}
#[derive(Debug)]
pub struct RenderState<'a> {
    pub models: &'a [RunModel],
    pub view: &'a View,
    pub run: usize,
    pub selected: usize,
    pub filter: AgentFilter,
    pub scroll: u16,
    pub expanded: bool,
    pub alive: Vec<bool>,
    pub dialog: Dialog,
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
            notice: None,
            monochrome: false,
            elapsed: None,
        }
    }
}
impl RenderState<'_> {
    #[must_use]
    pub fn read_only(&self) -> bool {
        !self.alive.get(self.run).copied().unwrap_or(false)
    }
    pub(crate) fn tag(&self, index: usize, model: &RunModel) -> (&'static str, Color) {
        if model.started
            && model.terminal.is_none()
            && !self.alive.get(index).copied().unwrap_or(false)
        {
            ("✗ interrumpido", Color::Red)
        } else {
            theme::run_tag(model)
        }
    }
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
        " · solo lectura"
    } else {
        ""
    };
    let usage = if model.agents.values().all(|agent| agent.usage_known) {
        format!("{} tokens", model.tokens())
    } else {
        format!("{} tokens conocidos + ?", model.tokens())
    };
    let elapsed = state.elapsed.map_or_else(
        || "tiempo ?".into(),
        |d| format!("{:02}:{:02}", d.as_secs() / 60, d.as_secs() % 60),
    );
    let warnings = match model.limits.len() {
        0 => String::new(),
        1 => " · ! 1 aviso".into(),
        n => format!(" · ! {n} avisos"),
    };
    vec![
        Line::styled(
            format!("{tag}{readonly} · {}", theme::line(&model.name)),
            theme::style(color, state.monochrome),
        ),
        Line::raw(format!("{usage} · {elapsed}{warnings}")),
    ]
}
fn footer(state: &RenderState<'_>, view: &View, width: u16) -> String {
    if state.dialog == Dialog::ConfirmStop {
        return "¿Parar ejecución? y confirma · n/Esc cancela".into();
    }
    if let Some(notice) = state.notice {
        return theme::line(notice);
    }
    if width < 60 {
        return "↑↓ q salir ↵ entrar".into();
    }
    let first = if matches!(view, View::Detail { .. }) {
        "j/k desplazar  Enter expandir  Esc atrás  f filtro"
    } else {
        "↑↓ mover  Enter/→ entrar  Esc/← atrás  f filtro"
    };
    format!("{first}\np pausa  x parar  r reiniciar  s guardar  q cerrar panel")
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
                Line::raw(format!("Ejecuciones ({})", state.models.len())),
                Line::raw(if state.read_only() {
                    "Seleccionada: solo lectura"
                } else {
                    "Seleccionada: controles activos"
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
        frame.render_widget(
            Paragraph::new("No hay ejecuciones. Esperando eventos…"),
            layout[1],
        );
    }
    frame.render_widget(
        Paragraph::new(footer(state, effective, area.width)).wrap(Wrap { trim: false }),
        layout[2],
    );
}
