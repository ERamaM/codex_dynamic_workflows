use super::RenderState;
use crate::{AgentModel, AgentState, RunModel, theme};
use ratatui::{Frame, layout::Rect, text::Line, widgets::Paragraph};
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

fn controls_line(agent: &AgentModel, read_only: bool) -> &'static str {
    if read_only {
        return "Controls unavailable: read-only (no live runner).";
    }
    match agent.state {
        AgentState::Running => "Controls available: inspect, stop, restart, steer.",
        AgentState::Queued => "Controls available: inspect, stop, restart (steer needs running).",
        AgentState::Completed => "Controls unavailable: agent is completed.",
        AgentState::Failed => "Controls unavailable: agent failed; use R to retry.",
        AgentState::Stopped => "Controls unavailable: agent is stopped; use R to retry.",
    }
}

fn content(
    agent: &AgentModel,
    expanded: bool,
    monochrome: bool,
    read_only: bool,
) -> Vec<Line<'static>> {
    let mut lines = vec![
        theme::agent_line(agent, monochrome),
        Line::raw(format!(
            "Attempt {} · generation {}",
            agent.attempt,
            agent.generation()
        )),
        Line::raw(theme::line(&format!("Phase: {}", agent.phase))),
        Line::raw(theme::line(controls_line(agent, read_only))),
        Line::raw(theme::line(&selected_model(agent))),
    ];
    if let Some(effort) = &agent.confirmed_effort {
        lines.push(Line::raw(theme::line(&format!(
            "Effort: {effort} (confirmed)"
        ))));
    } else if agent.spec.model.is_none() || agent.confirmed_model.is_some() {
        lines.push(Line::raw(theme::line(
            &agent.spec.effort.as_ref().map_or_else(
                || {
                    inherited(
                        "Effort",
                        agent.defaults.as_ref().and_then(|d| d.effort.as_deref()),
                    )
                },
                |effort| format!("Requested effort: {effort}"),
            ),
        )));
    }
    lines.extend([Line::raw(""), Line::raw("Prompt")]);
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

fn selected_model(agent: &AgentModel) -> String {
    if let Some(model) = &agent.confirmed_model {
        format!("Model: {model} (confirmed)")
    } else if let Some(model) = &agent.spec.model {
        if agent.confirmed_effort.is_some() {
            format!("Requested model: {model}")
        } else {
            format!(
                "Requested model: {model} · effort {}",
                agent.spec.effort.as_deref().unwrap_or("default")
            )
        }
    } else {
        inherited(
            "Model",
            agent.defaults.as_ref().and_then(|d| d.model.as_deref()),
        )
    }
}
fn tool_lines(agent: &AgentModel, expanded: bool) -> Vec<Line<'static>> {
    let mut lines = vec![];
    let count = agent.tools.len();
    let shown = if expanded { count } else { 10 };
    lines.push(Line::raw(if count <= shown {
        format!("Tools ({count})")
    } else {
        format!("Tools (latest {shown} of {count})")
    }));
    for call in agent.tools.iter().rev().take(shown).rev() {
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
    let shown = if expanded { 200 } else { 20 };
    lines.push(Line::raw(format!(
        "Activity (latest {} of {}; {} dropped)",
        agent.activity.len().min(shown),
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
    for entry in agent.activity.iter().rev().take(shown).rev() {
        let mut label = preview(&theme::activity_text(entry), expanded);
        if matches!(entry, wf_core::AgentEvent::ActivityDelta { .. })
            && agent.state == crate::AgentState::Running
            && agent
                .activity
                .back()
                .is_some_and(|latest| std::ptr::eq(latest, entry))
        {
            label.push_str("  · streaming…");
        }
        lines.extend(label.lines().map(|s| Line::raw(s.to_owned())));
    }
    let trace = Line::raw(theme::line(&format!(
        "Full trace [t]: agents/{}.jsonl",
        agent.id
    )));
    if expanded {
        lines.insert(1, trace);
    } else {
        lines.push(trace);
    }
    lines
}
fn wrapped(
    agent: &AgentModel,
    expanded: bool,
    monochrome: bool,
    read_only: bool,
    width: u16,
) -> Vec<Line<'static>> {
    let mut output = vec![];
    let options = textwrap::Options::new(usize::from(width.max(1)))
        .break_words(true)
        .wrap_algorithm(textwrap::WrapAlgorithm::FirstFit)
        .word_separator(textwrap::WordSeparator::AsciiSpace)
        .word_splitter(textwrap::WordSplitter::NoHyphenation);
    for (index, line) in content(agent, expanded, monochrome, read_only)
        .into_iter()
        .enumerate()
    {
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
#[derive(Debug, Default)]
pub(crate) struct DetailCache {
    cached: std::cell::RefCell<Option<(DetailKey, std::sync::Arc<[Line<'static>]>)>>,
}

#[derive(Debug, PartialEq, Eq)]
struct DetailKey {
    run: String,
    agent: String,
    revision: u64,
    expanded: bool,
    read_only: bool,
    width: u16,
}

impl DetailCache {
    pub(crate) fn lines(
        &self,
        run: &str,
        agent: &AgentModel,
        expanded: bool,
        read_only: bool,
        width: u16,
    ) -> std::sync::Arc<[Line<'static>]> {
        let mut cached = self.cached.borrow_mut();
        if let Some((key, lines)) = cached.as_ref()
            && key.run == run
            && key.agent == agent.id
            && key.revision == agent.revision
            && key.expanded == expanded
            && key.read_only == read_only
            && key.width == width
        {
            return lines.clone();
        }
        let lines: std::sync::Arc<[Line<'static>]> =
            wrapped(agent, expanded, true, read_only, width).into();
        *cached = Some((
            DetailKey {
                run: run.into(),
                agent: agent.id.clone(),
                revision: agent.revision,
                expanded,
                read_only,
                width,
            },
            lines.clone(),
        ));
        lines
    }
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
    let width = area.width.saturating_sub(2);
    let read_only = state.read_only();
    let lines = state.detail.map_or_else(
        || wrapped(agent, state.expanded, true, read_only, width).into(),
        |cache| cache.lines(&model.run_id, agent, state.expanded, read_only, width),
    );
    super::text_view(
        frame,
        area,
        state,
        theme::line(agent.label()),
        &lines,
        Some(theme::style(theme::agent_tag(agent).1, state.monochrome)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use wf_core::{AgentKey, AgentSpec, RunEvent};

    #[test]
    fn detail_wrap_cache_avoids_recompute_on_unchanged_revision() {
        let mut run = RunModel::default();
        run.apply(&RunEvent::AgentStarted {
            id: "a".into(),
            key: AgentKey("a".into()),
            spec: Box::new(AgentSpec::new("input")),
            attempt: 1,
            defaults: None,
        });
        let cache = DetailCache::default();
        let initial = cache.lines("run", &run.agents["a"], false, false, 58);
        let redraw = cache.lines("run", &run.agents["a"], false, false, 58);
        assert!(std::sync::Arc::ptr_eq(&initial, &redraw));
        run.apply(&RunEvent::AgentUpdate {
            id: "a".into(),
            event: wf_core::AgentEvent::Diagnostic {
                message: "changed".into(),
            },
        });
        let changed = cache.lines("run", &run.agents["a"], false, false, 58);
        assert!(!std::sync::Arc::ptr_eq(&initial, &changed));
        assert!(changed.iter().any(|row| row.to_string() == "changed"));
    }
}
