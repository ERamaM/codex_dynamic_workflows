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
                    "  {} · {} agentes · {} tokens conocidos",
                    theme::line(&model.run_id),
                    model.agents.len(),
                    model.tokens()
                )),
            ])
        })
        .collect();
    if items.is_empty() {
        frame.render_widget(
            Paragraph::new("No hay ejecuciones para este filtro")
                .block(Block::default().borders(Borders::ALL).title("Ejecuciones")),
            area,
        );
        return;
    }
    list(
        frame,
        area,
        items,
        state.selected,
        "Ejecuciones".into(),
        state.monochrome,
    );
}
