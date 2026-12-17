use super::{ProgressRow, RenderState, list, progress_rows};
use crate::{RunModel, theme};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::Color,
    text::{Line, Span},
    widgets::{Block, Borders, ListItem, Paragraph},
};
use std::fmt::Write as _;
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
    let symbol = if counts.running + counts.queued > 0 {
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
    let completed = counts
        .finished
        .saturating_sub(counts.failed + counts.stopped);
    let mut tally = format!(
        "{}/{total} · ✓ {completed}  ● {}  ✗ {}",
        counts.finished, counts.running, counts.failed
    );
    if counts.queued > 0 {
        let _ = write!(tally, "  ◷ {}", counts.queued);
    }
    if counts.stopped > 0 {
        let _ = write!(tally, "  ○ {}", counts.stopped);
    }
    if counts.total > 0 {
        let tokens = theme::compact(counts.tokens);
        let partial = if counts.unknown_usage { " + ?" } else { "" };
        let _ = write!(tally, " · {tokens}{partial} tok");
    }
    ListItem::new(Line::raw(format!(
        "{symbol} {} {tally}",
        theme::line(phase)
    )))
}
fn child_item(model: &RunModel, id: &str) -> Option<ListItem<'static>> {
    {
        model
            .children
            .iter()
            .find(|child| child.id == id)
            .map(|child| {
                let indent = "  ".repeat(child.depth.saturating_sub(1).min(3));
                let open = if model.collapsed_children.contains(id) {
                    "▸"
                } else {
                    "▾"
                };
                let status = match &child.status {
                    Some(RunStatus::Completed) => "completed",
                    Some(RunStatus::Failed { .. }) => "failed",
                    Some(RunStatus::Stopped | RunStatus::Interrupted) => "stopped",
                    None => "running",
                };
                ListItem::new(Line::raw(format!(
                    "{indent}{open} {} · {status}",
                    theme::line(&child.name)
                )))
            })
    }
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
            ProgressRow::Child(id) => child_item(model, &id),
            ProgressRow::Agent(id) => model.agents.get(&id).map(|agent| {
                let mut lines = theme::agent_lines(
                    agent,
                    state.monochrome,
                    usize::from(layout[0].width.saturating_sub(6)),
                    state.now_ms,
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
