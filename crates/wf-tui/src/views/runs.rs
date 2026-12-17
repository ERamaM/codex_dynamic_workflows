use super::{RenderState, list};
use crate::theme;
use ratatui::{
    Frame,
    layout::Rect,
    text::Line,
    widgets::{Block, Borders, ListItem, Paragraph},
};
pub(super) fn render(frame: &mut Frame<'_>, area: Rect, state: &RenderState<'_>) {
    let items: Vec<_> = state
        .models
        .iter()
        .enumerate()
        .filter(|(index, model)| {
            state
                .filter
                .matches_run(model, state.alive.get(*index).copied().unwrap_or(false))
        })
        .map(|(index, model)| {
            let (tag, color) = state.tag(index, model);
            ListItem::new(vec![
                Line::styled(
                    format!("{tag} {}", theme::line(&model.name)),
                    theme::style(color, state.monochrome),
                ),
                Line::raw(format!(
                    "  {} · {} agents · {} known tokens",
                    theme::line(&model.run_id),
                    model.agents.len(),
                    theme::compact(model.usage().effective_total())
                )),
            ])
        })
        .collect();
    let title = if state.filter == super::AgentFilter::All {
        "Runs".into()
    } else {
        format!("Runs · {}", state.filter.label())
    };
    if items.is_empty() {
        frame.render_widget(
            Paragraph::new("No runs match this filter")
                .block(Block::default().borders(Borders::ALL).title(title)),
            area,
        );
        return;
    }
    list(frame, area, items, state.selected, title, state.monochrome);
}
