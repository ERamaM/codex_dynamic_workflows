use super::{RenderState, list};
use crate::{RunModel, theme};
use ratatui::{
    Frame,
    layout::Rect,
    widgets::{Block, Borders, ListItem, Paragraph},
};
pub(super) fn render(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &RenderState<'_>,
    model: &RunModel,
    phase: &str,
) {
    let items: Vec<_> = model
        .agent_order
        .iter()
        .filter_map(|id| model.agents.get(id))
        .filter(|agent| agent.phase == phase && state.filter.matches(agent))
        .map(|agent| {
            ListItem::new(theme::agent_lines(
                agent,
                state.monochrome,
                usize::from(area.width.saturating_sub(4)),
                state.now_ms,
            ))
        })
        .collect();
    let title = format!("{} · {}", theme::line(phase), state.filter.label());
    if items.is_empty() {
        frame.render_widget(
            Paragraph::new("No agents match this filter")
                .block(Block::default().borders(Borders::ALL).title(title)),
            area,
        );
        return;
    }
    list(frame, area, items, state.selected, title, state.monochrome);
}
