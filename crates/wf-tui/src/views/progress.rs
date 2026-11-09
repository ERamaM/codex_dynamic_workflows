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
fn phase_item(model: &RunModel, phase: &str) -> ListItem<'static> {
    let counts = model.phase_counts(phase);
    if counts.total == 0 && model.terminal.is_some() {
        let state = if model.entered_phases.contains(phase) {
            "no agents"
        } else {
            "not entered"
        };
        return ListItem::new(Line::raw(format!("○ {} · {state}", theme::line(phase))));
    }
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
    ListItem::new(Line::raw(format!(
        "{symbol} {} {}/{total}",
        theme::line(phase),
        counts.finished
    )))
}
pub(super) fn render(frame: &mut Frame<'_>, area: Rect, state: &RenderState<'_>, model: &RunModel) {
    let mut messages = model
        .logs
        .iter()
        .map(|s| theme::line(s))
        .collect::<Vec<_>>();
    messages.extend(model.limits.iter().map(|s| format!("! {}", theme::line(s))));
    messages.extend(
        model
            .result_limits()
            .iter()
            .map(|s| format!("! {}", theme::line(s))),
    );
    if let Some(RunStatus::Failed { message }) = &model.terminal {
        messages.push(format!("Error: {}", theme::line(message)));
    }
    let log_height = if messages.is_empty() { 0 } else { 4 };
    let layout = Layout::vertical([Constraint::Min(0), Constraint::Length(log_height)]).split(area);
    let items = progress_rows(model, state.filter)
        .into_iter()
        .filter_map(|row| match row {
            ProgressRow::Phase(phase) => Some(phase_item(model, &phase)),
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
            "Phases".into()
        } else {
            format!("Phases · {}", state.filter.label())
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
                    "Notices and log (1 message)".into()
                } else {
                    format!("Notices and log (latest {} of {count})", count.min(2))
                }))
                .style(theme::style(Color::Yellow, state.monochrome))
                .wrap(Wrap { trim: false }),
            layout[1],
        );
    }
}
