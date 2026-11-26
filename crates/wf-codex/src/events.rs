//! Normalize exec JSONL observations (0.166/0.167) and optional 0.167 schema fields.
use serde_json::Value;
use wf_core::{ActivityKind, AgentEvent, ToolDetail, ToolStatus};

const TEXT_LIMIT: usize = 4096;
const FILE_LIMIT: usize = 50;
const NAME_LIMIT: usize = 1024;

pub(crate) fn activity(kind: ActivityKind, text: &str) -> AgentEvent {
    let end = text.floor_char_boundary(TEXT_LIMIT.min(text.len()));
    AgentEvent::Activity {
        kind,
        text: text[..end].into(),
        truncated: end < text.len(),
    }
}

fn tool_detail(item: &Value) -> Option<ToolDetail> {
    let exit_code = item.get("exit_code").and_then(Value::as_i64);
    let output = item
        .get("aggregated_output")
        .and_then(Value::as_str)
        .or_else(|| item.get("error")?.get("message")?.as_str())
        .or_else(|| item.get("query").and_then(Value::as_str));
    let mut truncated = output.is_some_and(|s| s.len() > TEXT_LIMIT);
    let output_tail = output.map(|s| {
        let start = s.ceil_char_boundary(s.len().saturating_sub(TEXT_LIMIT));
        s[start..].to_owned()
    });
    let mut files = vec![];
    if let Some(changes) = item.get("changes").and_then(Value::as_array) {
        for path in changes
            .iter()
            .filter_map(|c| c.get("path").and_then(Value::as_str))
        {
            if files.len() == FILE_LIMIT {
                truncated = true;
                break;
            }
            files.push(path.to_owned());
        }
    }
    (exit_code.is_some() || output_tail.is_some() || !files.is_empty()).then_some(ToolDetail {
        exit_code,
        output_tail,
        files,
        truncated,
    })
}

fn content(kind: ActivityKind, text: &str) -> ParsedLine {
    ParsedLine::Event(if text.is_empty() {
        AgentEvent::Heartbeat
    } else {
        activity(kind, text)
    })
}

fn plan(item: &Value) -> ParsedLine {
    let mut lines = vec![];
    if let Some(items) = item.get("items").and_then(Value::as_array) {
        for entry in items {
            if let Some(text) = entry
                .get("text")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                let mark = match entry.get("completed").and_then(Value::as_bool) {
                    Some(true) => "[x] ",
                    Some(false) => "[ ] ",
                    None => "",
                };
                lines.push(format!("{mark}{text}"));
            }
        }
    }
    content(ActivityKind::Plan, &lines.join("\n"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IgnoreReason {
    NonJson,
    UnknownType(String),
    MalformedKnownType(&'static str),
    Diagnostic(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedLine {
    Event(AgentEvent),
    Final(String),
    Completed { tokens: Option<(u64, u64)> },
    Failure { reason: String, retryable: bool },
    Ignored(IgnoreReason),
}

fn retryable(error: &Value, reason: &str) -> bool {
    if let Some(status) = error.get("status").and_then(Value::as_u64)
        && (status == 429 || (500..=599).contains(&status))
    {
        return true;
    }
    if let Some(code) = error.get("code").and_then(Value::as_str)
        && matches!(
            code,
            "rate_limit_exceeded"
                | "server_error"
                | "temporarily_unavailable"
                | "timeout"
                | "overloaded"
        )
    {
        return true;
    }
    let reason = reason.to_ascii_lowercase();
    reason.contains("rate limit")
        || reason.contains("too many requests")
        || reason.contains("overloaded")
        || reason.contains("connection reset")
        || reason.contains("connection timed out")
}

fn tool_name(name: &str) -> String {
    const SUFFIX: &str = " [truncated]";
    if name.len() <= NAME_LIMIT {
        return name.into();
    }
    let end = name.floor_char_boundary(NAME_LIMIT - SUFFIX.len());
    format!("{}{SUFFIX}", &name[..end])
}

fn message(value: &Value) -> String {
    value
        .get("message")
        .and_then(Value::as_str)
        .or_else(|| value.as_str())
        .unwrap_or("Codex did not provide an error message")
        .to_owned()
}

fn item(event_type: &str, value: &Value) -> ParsedLine {
    let Some(item) = value.get("item").filter(|item| item.is_object()) else {
        return ParsedLine::Ignored(IgnoreReason::MalformedKnownType("item"));
    };
    let Some(kind) = item.get("type").and_then(Value::as_str) else {
        return ParsedLine::Ignored(IgnoreReason::MalformedKnownType("item.type"));
    };
    let status = match item.get("status").and_then(Value::as_str) {
        Some("failed" | "cancelled" | "declined") => ToolStatus::Failed,
        _ if item
            .get("exit_code")
            .and_then(Value::as_i64)
            .is_some_and(|c| c != 0) =>
        {
            ToolStatus::Failed
        }
        Some("completed") => ToolStatus::Completed,
        _ if event_type == "item.completed" => ToolStatus::Completed,
        _ => ToolStatus::InProgress,
    };
    match kind {
        "agent_message" if event_type == "item.completed" => {
            item.get("text").and_then(Value::as_str).map_or(
                ParsedLine::Ignored(IgnoreReason::MalformedKnownType("agent_message.text")),
                |text| ParsedLine::Final(text.into()),
            )
        }
        "reasoning" if event_type == "item.completed" => content(
            ActivityKind::Reasoning,
            item.get("text").and_then(Value::as_str).unwrap_or(""),
        ),
        "todo_list" if event_type == "item.completed" => plan(item),
        "agent_message" | "reasoning" | "todo_list" => ParsedLine::Event(AgentEvent::Heartbeat),
        "command_execution" => ParsedLine::Event(AgentEvent::ToolCall {
            name: tool_name(
                item.get("command")
                    .and_then(Value::as_str)
                    .unwrap_or("command_execution"),
            ),
            status,
            detail: tool_detail(item),
        }),
        "mcp_tool_call" => {
            let Some(tool) = item.get("tool").and_then(Value::as_str) else {
                return ParsedLine::Ignored(IgnoreReason::MalformedKnownType("mcp_tool_call.tool"));
            };
            let name = item
                .get("server")
                .and_then(Value::as_str)
                .map_or_else(|| tool.into(), |server| format!("{server}.{tool}"));
            ParsedLine::Event(AgentEvent::ToolCall {
                name: tool_name(&name),
                status,
                detail: tool_detail(item),
            })
        }
        "file_change" | "web_search" => ParsedLine::Event(AgentEvent::ToolCall {
            name: kind.into(),
            status,
            detail: tool_detail(item),
        }),
        "error" => ParsedLine::Ignored(IgnoreReason::Diagnostic(message(item))),
        _ => ParsedLine::Ignored(IgnoreReason::UnknownType(format!("{event_type}:{kind}"))),
    }
}

#[must_use]
pub fn parse_event_line(line: &str) -> ParsedLine {
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return ParsedLine::Ignored(IgnoreReason::NonJson);
    };
    let Some(kind) = value.get("type").and_then(Value::as_str) else {
        return ParsedLine::Ignored(IgnoreReason::MalformedKnownType("event.type"));
    };
    match kind {
        "thread.started" => ParsedLine::Event(AgentEvent::Started {
            session_id: value
                .get("thread_id")
                .and_then(Value::as_str)
                .map(str::to_owned),
        }),
        "turn.started" => ParsedLine::Event(AgentEvent::Heartbeat),
        "turn.completed" => {
            let tokens = value.get("usage").and_then(|usage| {
                Some((
                    usage.get("input_tokens")?.as_u64()?,
                    usage.get("output_tokens")?.as_u64()?,
                ))
            });
            ParsedLine::Completed { tokens }
        }
        "turn.failed" => {
            let error = value.get("error").unwrap_or(&Value::Null);
            let reason = message(error);
            ParsedLine::Failure {
                retryable: retryable(error, &reason),
                reason,
            }
        }
        "error" => ParsedLine::Ignored(IgnoreReason::Diagnostic(message(&value))),
        "item.started" | "item.updated" | "item.completed" => item(kind, &value),
        _ => ParsedLine::Ignored(IgnoreReason::UnknownType(kind.into())),
    }
}
