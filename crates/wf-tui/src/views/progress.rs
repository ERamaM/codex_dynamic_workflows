use super::{ProgressRow, RenderState, list, progress_rows};
use crate::{RunModel, theme};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::Color,
    text::{Line, Span},
    widgets::{Block, Borders, ListItem, Paragraph},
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
    let limits = model.distinct_limits();
    let mut messages: Vec<_> = model
        .logs
        .iter()
        .filter(|log| !limits.contains(&log.as_str()))
        .map(|log| theme::line(log))
        .collect();
    messages.extend(
        limits
            .into_iter()
            .map(|limit| format!("! {}", theme::line(limit))),
    );
    let dropped = model.logs_dropped.saturating_add(model.limits_dropped);
    if dropped > 0 {
        messages.insert(0, format!("{dropped} older messages omitted"));
    }
    let failed = if let Some(RunStatus::Failed { message }) = &model.terminal {
        messages.push(format!("Error: {}", theme::line(message)));
        true
    } else {
        false
    };
    let log_height = if messages.is_empty() {
        0
    } else if area.height >= 8 {
        area.height.saturating_sub(5).min(4)
    } else {
        u16::from(failed && area.height > 0)
    };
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
        let bordered = log_height > 2;
        let shown = usize::from(if bordered { log_height - 2 } else { log_height });
        let width = usize::from(layout[1].width.saturating_sub(if bordered { 2 } else { 0 }));
        let visible = messages
            .into_iter()
            .rev()
            .take(shown)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|line| Line::raw(theme::clipped(&line, width)))
            .collect::<Vec<_>>();
        let mut log = Paragraph::new(visible).style(theme::style(Color::Yellow, state.monochrome));
        if bordered {
            let title: String = if count == 1 {
                "Notices and log (1 message)".into()
            } else {
                format!("Notices and log (latest {} of {count})", count.min(shown))
            };
            log = log.block(Block::default().borders(Borders::ALL).title(title));
        }
        frame.render_widget(log, layout[1]);
    }
}
