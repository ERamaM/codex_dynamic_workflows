use super::RenderState;
use crate::{AgentModel, RunModel, theme};
use ratatui::{
    Frame,
    layout::Rect,
    text::Line,
    widgets::{Block, Borders, Paragraph},
};
use wf_core::{AgentOutcome, ToolStatus};
fn preview(text: &str, expanded: bool) -> String {
    let text = theme::safe(text);
    if expanded || text.chars().count() <= 320 {
        text
    } else {
        format!(
            "{}… [Enter para expandir]",
            text.chars().take(320).collect::<String>()
        )
    }
}
fn content(agent: &AgentModel, expanded: bool, monochrome: bool) -> Vec<Line<'static>> {
    let mut lines = vec![
        theme::agent_line(agent, monochrome),
        Line::raw(format!("Intento {}", agent.attempt)),
        Line::raw(theme::line(&agent.spec.model.as_ref().map_or_else(
            || {
                inherited(
                    "Modelo",
                    agent.defaults.as_ref().and_then(|d| d.model.as_deref()),
                )
            },
            |model| {
                format!(
                    "Modelo pedido: {model} · esfuerzo {}",
                    agent.spec.effort.as_deref().unwrap_or("por defecto")
                )
            },
        ))),
        Line::raw(theme::line(&agent.spec.effort.as_ref().map_or_else(
            || {
                inherited(
                    "Esfuerzo",
                    agent.defaults.as_ref().and_then(|d| d.effort.as_deref()),
                )
            },
            |effort| format!("Esfuerzo pedido: {effort}"),
        ))),
        Line::raw(""),
        Line::raw("Prompt"),
    ];
    lines.extend(
        preview(&agent.spec.prompt, expanded)
            .lines()
            .map(|s| Line::raw(s.to_owned())),
    );
    let count = agent.tools.len();
    lines.push(Line::raw(if count <= 10 {
        format!("Herramientas ({count})")
    } else {
        format!("Herramientas (últimas 10 de {count})")
    }));
    for call in agent.tools.iter().rev().take(10).rev() {
        let symbol = match call.status {
            ToolStatus::Completed => "✓",
            ToolStatus::Failed => "✗",
            ToolStatus::InProgress => "●",
        };
        lines.push(Line::raw(format!("{symbol} {}", theme::line(&call.name))));
    }
    lines.push(Line::raw("Resultado"));
    let result = match &agent.outcome {
        Some(AgentOutcome::Completed { text, value, .. }) => value.as_ref().map_or_else(
            || text.clone(),
            |value| {
                serde_json::to_string_pretty(value)
                    .unwrap_or_else(|error| format!("Error de formato: {error}"))
            },
        ),
        Some(AgentOutcome::Failed { reason, .. }) => format!("Error: {reason}"),
        Some(AgentOutcome::Stopped) => "Agente detenido".into(),
        None => "Esperando resultado…".into(),
    };
    lines.extend(
        preview(&result, expanded)
            .lines()
            .map(|s| Line::raw(s.to_owned())),
    );
    if let Some(AgentOutcome::Completed {
        worktree: Some(tree),
        ..
    }) = &agent.outcome
    {
        lines.push(Line::raw(theme::line(&format!(
            "Worktree: {} · rama {} · cambios {}",
            tree.path.display(),
            tree.branch,
            tree.changed
        ))));
    }
    for message in &agent.diagnostics {
        lines.push(Line::raw(theme::line(message)));
    }
    lines
}
fn wrapped(agent: &AgentModel, expanded: bool, monochrome: bool, width: u16) -> Vec<Line<'static>> {
    let mut output = vec![];
    let options = textwrap::Options::new(usize::from(width.max(1)))
        .break_words(true)
        .word_splitter(textwrap::WordSplitter::NoHyphenation);
    for (index, line) in content(agent, expanded, monochrome).into_iter().enumerate() {
        let text = line.to_string();
        let chunks = textwrap::wrap(&text, &options);
        let style = if index == 0 {
            theme::style(theme::agent_tag(agent).1, monochrome)
        } else {
            line.style
        };
        if chunks.is_empty() {
            output.push(Line::raw(""));
        } else {
            for chunk in chunks {
                output.push(Line::styled(chunk.into_owned(), style));
            }
        }
    }
    output
}
fn inherited(label: &str, hint: Option<&str>) -> String {
    hint.map_or_else(
        || format!("{label}: por defecto (no disponible)"),
        |hint| format!("{label}: por defecto (configuración: {hint}, sin confirmar)"),
    )
}
pub(super) fn max_scroll(agent: &AgentModel, expanded: bool, width: u16, height: u16) -> usize {
    let footer = if height > 5 && width >= 60 { 2 } else { 1 };
    let visible = usize::from(height.saturating_sub(2 + footer + 2));
    if visible == 0 {
        return 0;
    }
    wrapped(agent, expanded, true, width.saturating_sub(2))
        .len()
        .saturating_sub(visible)
}
pub(super) fn render(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &RenderState<'_>,
    model: &RunModel,
    id: &str,
) {
    if area.is_empty() {
        return;
    }
    let Some(agent) = model.agents.get(id) else {
        frame.render_widget(Paragraph::new("Agente no disponible"), area);
        return;
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .title(theme::line(agent.label()));
    let inner = block.inner(area);
    if inner.is_empty() {
        frame.render_widget(block, area);
        return;
    }
    let lines = wrapped(agent, state.expanded, state.monochrome, inner.width)
        .into_iter()
        .skip(state.scroll)
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(lines).block(block), area);
}
