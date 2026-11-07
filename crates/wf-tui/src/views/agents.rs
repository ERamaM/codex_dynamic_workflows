use super::{RenderState, list};
use crate::{RunModel, theme};
use ratatui::{Frame, layout::Rect, widgets::ListItem};
pub(super) fn render(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &RenderState<'_>,
    model: &RunModel,
    phase: &str,
) {
    let items = model
        .agent_order
        .iter()
        .filter_map(|id| model.agents.get(id))
        .filter(|agent| agent.phase == phase && state.filter.matches(agent))
        .map(|agent| {
            ListItem::new(theme::agent_lines(
                agent,
                state.monochrome,
                usize::from(area.width.saturating_sub(4)),
            ))
        })
        .collect();
    list(
        frame,
        area,
        items,
        state.selected,
        format!("{} · {}", theme::line(phase), state.filter.label()),
        state.monochrome,
    );
}
