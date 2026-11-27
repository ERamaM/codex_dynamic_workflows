use super::{RenderState, text_view, wrap_text};
use crate::{RunModel, theme};
use ratatui::{Frame, layout::Rect, text::Line};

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

pub(super) fn render(frame: &mut Frame<'_>, area: Rect, state: &RenderState<'_>, model: &RunModel) {
    text_view(
        frame,
        area,
        state,
        "Logs and limits".into(),
        &lines(model, area.width.saturating_sub(2)),
        None,
    );
}
