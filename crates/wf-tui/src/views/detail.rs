use super::RenderState;
use crate::{AgentModel, RunModel, theme};
use ratatui::{
    Frame,
    layout::Rect,
    text::Line,
    widgets::{Block, Borders, Paragraph},
};
use wf_core::AgentOutcome;
fn preview(text: &str, expanded: bool) -> String {
    let text = theme::safe(text);
    if expanded || text.chars().count() <= 320 {
        text
    } else {
        format!(
            "{}… [Press Enter to expand]",
            text.chars().take(320).collect::<String>()
        )
    }
}
fn confirmed_telemetry(agent: &AgentModel, lines: &mut Vec<Line<'static>>) {
    if let Some(model) = &agent.confirmed_model {
        lines.push(Line::raw(theme::line(&format!("Confirmed model: {model}"))));
    }
    if let Some(effort) = &agent.confirmed_effort {
        lines.push(Line::raw(theme::line(&format!(
            "Confirmed effort: {effort}"
        ))));
    }
    if agent.usage_known || agent.pending_usage.is_some() {
        let mut usage = agent.usage;
        usage.accumulate(agent.pending_usage.unwrap_or_default());
        lines.push(Line::raw(format!(
            "Tokens | uncached {} | cached {} | output {} | reasoning {}",
            usage.uncached_input(),
            usage.cached_input,
            usage.output,
            usage.reasoning_output,
        )));
    }
}

fn content(agent: &AgentModel, expanded: bool, monochrome: bool) -> Vec<Line<'static>> {
    let mut lines = vec![
        theme::agent_line(agent, monochrome),
        Line::raw(format!("Attempt {}", agent.attempt)),
        Line::raw(theme::line(&agent.spec.model.as_ref().map_or_else(
            || {
                inherited(
                    "Model",
                    agent.defaults.as_ref().and_then(|d| d.model.as_deref()),
                )
            },
            |model| {
                format!(
                    "Requested model: {model} · effort {}",
                    agent.spec.effort.as_deref().unwrap_or("default")
                )
            },
        ))),
        Line::raw(theme::line(&agent.spec.effort.as_ref().map_or_else(
            || {
                inherited(
                    "Effort",
                    agent.defaults.as_ref().and_then(|d| d.effort.as_deref()),
                )
            },
            |effort| format!("Requested effort: {effort}"),
        ))),
        Line::raw(""),
        Line::raw("Prompt"),
    ];
    lines.extend(
        preview(&agent.spec.prompt, expanded)
            .lines()
            .map(|s| Line::raw(s.to_owned())),
    );
    if let Some(role) = &agent.spec.resolved_type {
        lines.push(Line::raw(theme::line(&format!(
            "Type: {} · origin: {}",
            role.name, role.source
        ))));
        if expanded && !role.instructions.is_empty() {
            lines.push(Line::raw("Type instructions"));
            lines.extend(
                theme::safe(&role.instructions)
                    .lines()
                    .map(|s| Line::raw(s.to_owned())),
            );
        }
    }
    confirmed_telemetry(agent, &mut lines);
    lines.extend(activity_lines(agent, expanded));
    lines.extend(tool_lines(agent, expanded));
    lines.push(Line::raw("Result"));
    let result = match &agent.outcome {
        Some(AgentOutcome::Completed { text, value, .. }) => value.as_ref().map_or_else(
            || text.clone(),
            |value| {
                serde_json::to_string_pretty(value)
                    .unwrap_or_else(|error| format!("Formatting error: {error}"))
            },
        ),
        Some(AgentOutcome::Failed { reason, .. }) => format!("Error: {reason}"),
        Some(AgentOutcome::Stopped) => "Agent stopped".into(),
        None => "Waiting for result…".into(),
    };
    lines.extend(
        preview(&result, expanded)
            .lines()
            .map(|s| Line::raw(s.to_owned())),
    );
    if let Some(AgentOutcome::Completed {
        worktree: Some(tree),
        ..
    }) = &agent.outcome
    {
        lines.push(Line::raw(theme::line(&format!(
            "Worktree: {} · branch {} · changes {}",
            tree.path.display(),
            tree.branch,
            tree.changed
        ))));
    }
    for message in &agent.diagnostics {
        lines.push(Line::raw(theme::line(message)));
    }
    lines
}
fn tool_lines(agent: &AgentModel, expanded: bool) -> Vec<Line<'static>> {
    let mut lines = vec![];
    let count = agent.tools.len();
    lines.push(Line::raw(if count <= 10 {
        format!("Tools ({count})")
    } else {
        format!("Tools (latest 10 of {count})")
    }));
    for call in agent.tools.iter().rev().take(10).rev() {
        lines.push(Line::raw(theme::tool_line(
            &call.name,
            call.status,
            call.detail.as_ref(),
        )));
        if expanded
            && let Some(output) = call
                .detail
                .as_ref()
                .and_then(|detail| detail.output_tail.as_deref())
        {
            lines.push(Line::raw("Output tail:"));
            lines.extend(theme::safe(output).lines().map(|s| Line::raw(s.to_owned())));
        }
    }
    lines
}
fn activity_lines(agent: &AgentModel, expanded: bool) -> Vec<Line<'static>> {
    let mut lines = vec![];
    lines.push(Line::raw(format!(
        "Activity (latest {} of {}; {} dropped)",
        agent.activity.len().min(20),
        agent.activity.len(),
        agent.activity_dropped
    )));
    if agent.activity.is_empty() {
        lines.push(Line::raw(if agent.reused {
            "Reused: no activity in this run"
        } else {
            "No activity recorded"
        }));
    }
    for entry in agent.activity.iter().rev().take(20).rev() {
        lines.extend(
            preview(&theme::activity_text(entry), expanded)
                .lines()
                .map(|s| Line::raw(s.to_owned())),
        );
    }
    lines.push(Line::raw(theme::line(&format!(
        "Full trace: agents/{}.jsonl",
        agent.id
    ))));
    lines
}
fn wrapped(agent: &AgentModel, expanded: bool, monochrome: bool, width: u16) -> Vec<Line<'static>> {
    let mut output = vec![];
    let options = textwrap::Options::new(usize::from(width.max(1)))
        .break_words(true)
        .word_splitter(textwrap::WordSplitter::NoHyphenation);
    for (index, line) in content(agent, expanded, monochrome).into_iter().enumerate() {
        let text = line.to_string();
        let chunks = textwrap::wrap(&text, &options);
        let style = if index == 0 {
            theme::style(theme::agent_tag(agent).1, monochrome)
        } else {
            line.style
        };
        if chunks.is_empty() {
            output.push(Line::raw(""));
        } else {
            for chunk in chunks {
                output.push(Line::styled(chunk.into_owned(), style));
            }
        }
    }
    output
}
fn inherited(label: &str, hint: Option<&str>) -> String {
    hint.map_or_else(
        || format!("{label}: default (unavailable)"),
        |hint| format!("{label}: default (configured: {hint}, unconfirmed)"),
    )
}
pub(super) fn max_scroll(agent: &AgentModel, expanded: bool, width: u16, height: u16) -> usize {
    let footer = if height > 5 && width >= 60 { 2 } else { 1 };
    let visible = usize::from(height.saturating_sub(2 + footer + 2));
    if visible == 0 {
        return 0;
    }
    wrapped(agent, expanded, true, width.saturating_sub(2))
        .len()
        .saturating_sub(visible)
}
pub(super) fn render(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &RenderState<'_>,
    model: &RunModel,
    id: &str,
) {
    if area.is_empty() {
        return;
    }
    let Some(agent) = model.agents.get(id) else {
        frame.render_widget(Paragraph::new("Agent unavailable"), area);
        return;
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .title(theme::line(agent.label()));
    let inner = block.inner(area);
    if inner.is_empty() {
        frame.render_widget(block, area);
        return;
    }
    let lines = wrapped(agent, state.expanded, state.monochrome, inner.width)
        .into_iter()
        .skip(state.scroll)
        .take(usize::from(inner.height))
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(lines).block(block), area);
}
