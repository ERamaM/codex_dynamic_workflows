use crate::{AgentModel, AgentState, RunModel};
use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};
use std::fmt::Write;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
use wf_core::{ActivityKind, AgentEvent, RunStatus, ToolDetail, ToolStatus};

pub(crate) fn tool_line(name: &str, status: ToolStatus, detail: Option<&ToolDetail>) -> String {
    let symbol = match status {
        ToolStatus::Completed => "✓",
        ToolStatus::Failed => "✗",
        ToolStatus::InProgress => "●",
    };
    let mut text = format!("{symbol} {}", line(name));
    if let Some(detail) = detail {
        if let Some(code) = detail.exit_code {
            let _ = write!(text, " (exit {code})");
        }
        if !detail.files.is_empty() {
            text.push_str(": ");
            text.push_str(
                &detail
                    .files
                    .iter()
                    .take(2)
                    .map(|path| line(path))
                    .collect::<Vec<_>>()
                    .join(", "),
            );
            if detail.files.len() > 2 {
                let _ = write!(text, " (+{})", detail.files.len() - 2);
            }
        }
        if detail.truncated {
            text.push_str(" [truncated]");
        }
    }
    text
}

const fn activity_label(kind: ActivityKind) -> &'static str {
    match kind {
        ActivityKind::Message => "Message",
        ActivityKind::Reasoning => "Reasoning",
        ActivityKind::Plan => "Plan",
    }
}

pub(crate) fn activity_text(event: &AgentEvent) -> String {
    match event {
        AgentEvent::Activity {
            kind,
            text,
            truncated,
        } => {
            let label = activity_label(*kind);
            format!(
                "{label}: {}{}",
                safe(text),
                if *truncated { " [truncated]" } else { "" }
            )
        }
        AgentEvent::ActivityDelta { kind, delta, .. } => {
            format!("{}: {}", activity_label(*kind), safe(delta))
        }
        AgentEvent::ToolCall {
            name,
            status,
            detail,
        } => tool_line(name, *status, detail.as_ref()),
        _ => String::new(),
    }
}

pub(crate) fn clipped(text: &str, width: usize) -> String {
    if UnicodeWidthStr::width(text) <= width {
        return text.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut end = 0;
    let mut used = 0;
    for grapheme in text.graphemes(true) {
        let size = grapheme.width();
        if used + size >= width {
            break;
        }
        used += size;
        end += grapheme.len();
    }
    format!("{}…", &text[..end])
}
pub(crate) fn agent_lines(
    agent: &AgentModel,
    monochrome: bool,
    width: usize,
    now_ms: Option<u64>,
) -> Vec<Line<'static>> {
    let mut heading = agent_line(agent, monochrome);
    if let Some(seconds) = agent.runtime_seconds(now_ms) {
        heading
            .spans
            .push(Span::raw(format!(" · {}", duration(seconds))));
    }
    let mut lines = vec![heading];
    if agent.state == AgentState::Running {
        let preview = agent
            .activity
            .back()
            .map_or_else(|| "No activity recorded".into(), activity_text);
        lines.push(Line::raw(clipped(&line(&preview), width)));
    }
    lines
}

pub(crate) fn duration(seconds: u64) -> String {
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

pub(crate) fn style(color: Color, monochrome: bool) -> Style {
    if monochrome {
        Style::default()
    } else {
        Style::default().fg(color)
    }
}
pub(crate) fn safe(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' && chars.peek() == Some(&'\n') {
            continue;
        }
        if ch == '\t' {
            output.push_str("    ");
        } else if (ch.is_control() && ch != '\n')
            || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' | '\u{061c}')
        {
            output.extend(ch.escape_default());
        } else {
            output.push(ch);
        }
    }
    output
}
pub(crate) fn line(text: &str) -> String {
    safe(text).replace('\n', " ")
}
pub(crate) fn agent_tag(agent: &AgentModel) -> (&'static str, Color) {
    match agent.state {
        AgentState::Queued => ("○ queued", Color::DarkGray),
        AgentState::Running => ("● running", Color::Cyan),
        AgentState::Completed if agent.reused => ("✓ reused", Color::Green),
        AgentState::Completed => ("✓ completed", Color::Green),
        AgentState::Failed => ("✗ failed", Color::Red),
        AgentState::Stopped => ("○ stopped", Color::Yellow),
    }
}
pub(crate) fn run_tag(model: &RunModel) -> (&'static str, Color) {
    match &model.terminal {
        Some(RunStatus::Completed) if model.result_incomplete() => {
            ("! incomplete result", Color::Yellow)
        }
        Some(RunStatus::Completed) => ("✓ script finished", Color::Green),
        Some(RunStatus::Failed { .. }) => ("✗ failed", Color::Red),
        Some(RunStatus::Stopped) => ("○ stopped", Color::Yellow),
        Some(RunStatus::Interrupted) => ("✗ interrupted", Color::Red),
        None if !model.started => ("○ waiting for events", Color::DarkGray),
        None if model.paused => ("○ paused", Color::Yellow),
        None => ("● running", Color::Cyan),
    }
}
pub(crate) fn tokens(agent: &AgentModel) -> String {
    if agent.usage_known {
        agent.tokens().to_string()
    } else {
        "?".into()
    }
}
pub(crate) fn agent_line(agent: &AgentModel, monochrome: bool) -> Line<'static> {
    let (tag, color) = agent_tag(agent);
    let tools = if agent.tools_total == 1 {
        "tool"
    } else {
        "tools"
    };
    Line::from(vec![
        Span::styled(tag, style(color, monochrome)),
        Span::raw(format!(
            " {} · {} · {} {tools} · tokens {}",
            line(agent.label()),
            line(&model_label(agent)),
            agent.tools_total,
            tokens(agent)
        )),
    ])
}
fn model_label(agent: &AgentModel) -> String {
    match (
        agent
            .confirmed_model
            .as_deref()
            .or(agent.spec.model.as_deref()),
        agent
            .confirmed_effort
            .as_deref()
            .or(agent.spec.effort.as_deref()),
    ) {
        (None, None) => "default".into(),
        (model, effort) => format!(
            "{}/{}",
            model.unwrap_or("default"),
            effort.unwrap_or("default")
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::safe;

    #[test]
    fn safe_normalizes_crlf_and_escapes_bidi_controls() {
        assert_eq!(
            safe("first\r\nsecond\u{202e}\u{2066}\u{200f}\u{061c}\r"),
            "first\nsecond\\u{202e}\\u{2066}\\u{200f}\\u{61c}\\r"
        );
    }
}
