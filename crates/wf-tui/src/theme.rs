use crate::{AgentModel, AgentState, RunModel};
use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};
use wf_core::RunStatus;

pub(crate) fn style(color: Color, monochrome: bool) -> Style {
    if monochrome {
        Style::default()
    } else {
        Style::default().fg(color)
    }
}
pub(crate) fn safe(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == '\t' {
            output.push_str("    ");
        } else if ch.is_control() && ch != '\n' {
            output.extend(ch.escape_default());
        } else {
            output.push(ch);
        }
    }
    output
}
pub(crate) fn line(text: &str) -> String {
    safe(text).replace('\n', " ")
}
pub(crate) fn agent_tag(agent: &AgentModel) -> (&'static str, Color) {
    match agent.state {
        AgentState::Queued => ("○ pendiente", Color::DarkGray),
        AgentState::Running => ("● en curso", Color::Cyan),
        AgentState::Completed if agent.reused => ("✓ reutilizado", Color::Green),
        AgentState::Completed => ("✓ terminado", Color::Green),
        AgentState::Failed => ("✗ fallido", Color::Red),
        AgentState::Stopped => ("○ detenido", Color::Yellow),
    }
}
pub(crate) fn run_tag(model: &RunModel) -> (&'static str, Color) {
    match &model.terminal {
        Some(RunStatus::Completed) => ("✓ terminado", Color::Green),
        Some(RunStatus::Failed { .. }) => ("✗ fallido", Color::Red),
        Some(RunStatus::Stopped) => ("○ detenido", Color::Yellow),
        Some(RunStatus::Interrupted) => ("✗ interrumpido", Color::Red),
        None if !model.started => ("○ esperando eventos", Color::DarkGray),
        None if model.paused => ("○ pausado", Color::Yellow),
        None => ("● en curso", Color::Cyan),
    }
}
pub(crate) fn tokens(agent: &AgentModel) -> String {
    if agent.usage_known {
        agent.tokens().to_string()
    } else {
        "?".into()
    }
}
pub(crate) fn agent_line(agent: &AgentModel, monochrome: bool) -> Line<'static> {
    let (tag, color) = agent_tag(agent);
    let tools = if agent.tools.len() == 1 {
        "herramienta"
    } else {
        "herramientas"
    };
    Line::from(vec![
        Span::styled(tag, style(color, monochrome)),
        Span::raw(format!(
            " {} · {} · {} {tools} · tokens {}",
            line(agent.label()),
            line(&model_label(agent)),
            agent.tools.len(),
            tokens(agent)
        )),
    ])
}
fn model_label(agent: &AgentModel) -> String {
    match (&agent.spec.model, &agent.spec.effort) {
        (None, None) => "por defecto".into(),
        (model, effort) => format!(
            "{}/{}",
            model.as_deref().unwrap_or("por defecto"),
            effort.as_deref().unwrap_or("por defecto")
        ),
    }
}
