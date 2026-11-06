//! Normalize the public exec JSONL protocol observed in Codex 0.166.0.
use serde_json::Value;
use wf_core::{AgentEvent, ToolStatus};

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
    reason.starts_with("rate limit")
        || reason.contains("connection reset")
        || reason.contains("connection timed out")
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
        Some("failed" | "cancelled") => ToolStatus::Failed,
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
        "agent_message" | "reasoning" | "todo_list" => ParsedLine::Event(AgentEvent::Heartbeat),
        "command_execution" => ParsedLine::Event(AgentEvent::ToolCall {
            name: item
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or("command_execution")
                .into(),
            status,
        }),
        "mcp_tool_call" => {
            let Some(tool) = item.get("tool").and_then(Value::as_str) else {
                return ParsedLine::Ignored(IgnoreReason::MalformedKnownType("mcp_tool_call.tool"));
            };
            let name = item
                .get("server")
                .and_then(Value::as_str)
                .map_or_else(|| tool.into(), |server| format!("{server}.{tool}"));
            ParsedLine::Event(AgentEvent::ToolCall { name, status })
        }
        "file_change" | "web_search" => ParsedLine::Event(AgentEvent::ToolCall {
            name: kind.into(),
            status,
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
