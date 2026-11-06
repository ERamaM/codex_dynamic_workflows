use super::RenderState;
use crate::{RunModel, theme};
use ratatui::{
    Frame,
    layout::Rect,
    text::Line,
    widgets::{Block, Borders, Paragraph, Wrap},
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
pub(super) fn render(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &RenderState<'_>,
    model: &RunModel,
    id: &str,
) {
    let Some(agent) = model.agents.get(id) else {
        frame.render_widget(Paragraph::new("Agente no disponible"), area);
        return;
    };
    let mut lines = vec![
        theme::agent_line(agent, state.monochrome),
        Line::raw(format!("Intento {}", agent.attempt)),
        Line::raw(""),
        Line::raw("Prompt"),
    ];
    lines.extend(
        preview(&agent.spec.prompt, state.expanded)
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
        preview(&result, state.expanded)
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
    frame.render_widget(
        Paragraph::new(lines)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(theme::line(agent.label())),
            )
            .wrap(Wrap { trim: false })
            .scroll((state.scroll, 0)),
        area,
    );
}
