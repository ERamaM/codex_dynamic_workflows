use super::{ProgressRow, RenderState, list, progress_rows};
use crate::{RunModel, theme};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::Color,
    text::{Line, Span},
    widgets::{Block, Borders, ListItem, Paragraph, Wrap},
};
use wf_core::RunStatus;
pub(super) fn render(frame: &mut Frame<'_>, area: Rect, state: &RenderState<'_>, model: &RunModel) {
    let mut messages = model
        .logs
        .iter()
        .map(|s| theme::line(s))
        .collect::<Vec<_>>();
    messages.extend(model.limits.iter().map(|s| format!("! {}", theme::line(s))));
    if let Some(RunStatus::Failed { message }) = &model.terminal {
        messages.push(format!("Error: {}", theme::line(message)));
    }
    let log_height = if messages.is_empty() { 0 } else { 4 };
    let layout = Layout::vertical([Constraint::Min(0), Constraint::Length(log_height)]).split(area);
    let items = progress_rows(model, state.filter)
        .into_iter()
        .filter_map(|row| match row {
            ProgressRow::Phase(phase) => {
                let counts = model.phase_counts(&phase);
                let symbol = if counts.running > 0 {
                    "●"
                } else if counts.failed > 0 {
                    "✗"
                } else if counts.stopped > 0 {
                    "○"
                } else if counts.total > 0 {
                    "✓"
                } else {
                    "○"
                };
                let total = if counts.total == 0 && model.terminal.is_none() {
                    "?".into()
                } else {
                    counts.total.to_string()
                };
                Some(ListItem::new(Line::raw(format!(
                    "{symbol} {} {}/{total}",
                    theme::line(&phase),
                    counts.finished
                ))))
            }
            ProgressRow::Agent(id) => model.agents.get(&id).map(|agent| {
                let mut lines = theme::agent_lines(
                    agent,
                    state.monochrome,
                    usize::from(layout[0].width.saturating_sub(6)),
                );
                for line in &mut lines {
                    line.spans.insert(0, Span::raw("  "));
                }
                ListItem::new(lines)
            }),
        })
        .collect();
    list(
        frame,
        layout[0],
        items,
        state.selected,
        if state.filter == super::AgentFilter::All {
            "Fases".into()
        } else {
            format!("Fases · {}", state.filter.label())
        },
        state.monochrome,
    );
    if log_height > 0 {
        let count = messages.len();
        let visible = messages
            .into_iter()
            .rev()
            .take(2)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(Line::raw)
            .collect::<Vec<_>>();
        frame.render_widget(
            Paragraph::new(visible)
                .block(Block::default().borders(Borders::ALL).title(if count == 1 {
                    "Avisos y log (1 mensaje)".into()
                } else {
                    format!("Avisos y log (últimos {} de {count})", count.min(2))
                }))
                .style(theme::style(Color::Yellow, state.monochrome))
                .wrap(Wrap { trim: false }),
            layout[1],
        );
    }
}
