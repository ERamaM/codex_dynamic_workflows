use super::{RenderState, TextCache, text_view, wrap_text};
use crate::{RunModel, theme};
use ratatui::{Frame, layout::Rect, text::Line};
use std::sync::Arc;

pub(crate) fn lines(model: &RunModel, width: u16) -> Vec<Line<'static>> {
    if model.transcript.is_empty() {
        return vec![Line::raw("No logs or limits recorded.")];
    }
    let mut lines = vec![];
    if model.transcript_dropped > 0 {
        lines.push(Line::raw(format!(
            "{} earlier entries omitted from this panel. See events.jsonl.",
            model.transcript_dropped
        )));
    }
    for entry in &model.transcript {
        let text = theme::safe(&entry.message);
        let prefix = if entry.warning { "Limit  " } else { "Log    " };
        lines.extend(wrap_text(&format!("{prefix}{text}"), width));
    }
    lines
}

pub(crate) fn cached(
    model: &RunModel,
    width: u16,
    cache: Option<&TextCache>,
) -> Arc<[Line<'static>]> {
    cache.map_or_else(
        || lines(model, width).into(),
        |cache| {
            cache.lines(
                &model.run_id,
                model.transcript_revision,
                width,
                (false, false),
                || lines(model, width),
            )
        },
    )
}

pub(super) fn render(frame: &mut Frame<'_>, area: Rect, state: &RenderState<'_>, model: &RunModel) {
    text_view(
        frame,
        area,
        state,
        "Logs and limits".into(),
        &cached(model, area.width.saturating_sub(2), state.logs),
        None,
    );
}
