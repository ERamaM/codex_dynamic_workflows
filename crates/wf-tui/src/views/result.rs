use super::{RenderState, text_view, wrap_text};
use crate::{RunModel, theme};
use ratatui::{Frame, layout::Rect, text::Line};
use serde_json::Value;

pub(crate) fn result_text(model: &RunModel) -> Option<String> {
    serde_json::to_string_pretty(model.result.as_ref()?).ok()
}

pub(crate) fn lines(model: &RunModel, width: u16, expanded: bool) -> Vec<Line<'static>> {
    let text = if expanded {
        result_text(model)
    } else {
        model.result.as_ref().map(|value| match value {
            Value::Object(values) => values
                .iter()
                .map(|(key, value)| format!("{key}  {}", fold(value)))
                .collect::<Vec<_>>()
                .join("\n"),
            Value::Array(_) => fold(value),
            _ => value.to_string(),
        })
    };
    wrap_text(
        &text.map_or_else(
            || {
                if model.terminal.is_some() {
                    "No saved result is available.".into()
                } else {
                    "Result will appear when the workflow finishes.".into()
                }
            },
            |text| theme::safe(&text),
        ),
        width,
    )
}

fn fold(value: &Value) -> String {
    match value {
        Value::Object(values) => format!(
            "{{…}}  {} field{}",
            values.len(),
            if values.len() == 1 { "" } else { "s" }
        ),
        Value::Array(values) => format!(
            "[…]  {} item{}",
            values.len(),
            if values.len() == 1 { "" } else { "s" }
        ),
        value => value.to_string(),
    }
}

pub(super) fn render(frame: &mut Frame<'_>, area: Rect, state: &RenderState<'_>, model: &RunModel) {
    let title = if state.expanded {
        "Result · Enter to fold"
    } else {
        "Result · Enter to expand"
    };
    text_view(
        frame,
        area,
        state,
        title.into(),
        &lines(model, area.width.saturating_sub(2), state.expanded),
        None,
    );
}
