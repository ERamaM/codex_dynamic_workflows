use super::{RenderState, list};
use crate::theme;
use ratatui::{Frame, layout::Rect, text::Line, widgets::ListItem};
pub(super) fn render(frame: &mut Frame<'_>, area: Rect, state: &RenderState<'_>) {
    let items = state
        .models
        .iter()
        .enumerate()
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
    list(
        frame,
        area,
        items,
        state.selected,
        "Ejecuciones".into(),
        state.monochrome,
    );
}
