//! Normalize exec JSONL observations (0.166/0.167) and optional 0.167 schema fields.
use serde_json::Value;
use wf_core::{ActivityKind, AgentEvent, FailureKind, TokenUsage, ToolDetail, ToolStatus};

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
    tool_detail_from(exit_code, output, item.get("changes"))
}

pub(crate) fn tool_detail_from(
    exit_code: Option<i64>,
    output: Option<&str>,
    changes: Option<&Value>,
) -> Option<ToolDetail> {
    let mut truncated = output.is_some_and(|s| s.len() > TEXT_LIMIT);
    let output_tail = output.map(|s| {
        let start = s.ceil_char_boundary(s.len().saturating_sub(TEXT_LIMIT));
        s[start..].to_owned()
    });
    let mut files = vec![];
    if let Some(changes) = changes.and_then(Value::as_array) {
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
    Completed {
        tokens: Option<TokenUsage>,
    },
    Failure {
        reason: String,
        retryable: bool,
        kind: FailureKind,
    },
    Ignored(IgnoreReason),
}

fn parse_usage(usage: &Value) -> Option<TokenUsage> {
    let count = |key| usage.get(key).and_then(Value::as_u64);
    Some(TokenUsage {
        input: count("input_tokens")?,
        output: count("output_tokens")?,
        cached_input: count("cached_input_tokens").unwrap_or_default(),
        cache_write_input: count("cache_write_input_tokens").unwrap_or_default(),
        reasoning_output: count("reasoning_output_tokens").unwrap_or_default(),
    })
}

fn retry_after_ms(error: &Value) -> Option<u64> {
    fn number(value: &Value) -> Option<u64> {
        value.as_u64().or_else(|| value.as_str()?.parse().ok())
    }

    error
        .get("retry_after_ms")
        .or_else(|| error.get("retryAfterMs"))
        .and_then(number)
        .or_else(|| {
            let delay = error.get("retry_after")?;
            let seconds = delay.as_f64().or_else(|| delay.as_str()?.parse().ok())?;
            let delay = std::time::Duration::try_from_secs_f64(seconds).ok()?;
            u64::try_from(delay.as_millis()).ok()
        })
}

pub(crate) fn failure_kind(error: &Value, reason: &str) -> FailureKind {
    let code = error
        .get("code")
        .and_then(Value::as_str)
        .or_else(|| error.get("type").and_then(Value::as_str));
    let status = error
        .get("status")
        .or_else(|| error.get("status_code"))
        .and_then(|status| status.as_u64().or_else(|| status.as_str()?.parse().ok()));
    let reason = reason.to_ascii_lowercase();
    if matches!(
        code,
        Some("insufficient_quota" | "quota_exhausted" | "usage_limit_reached")
    ) || reason.contains("insufficient_quota")
        || reason.contains("quota exhausted")
        || reason.contains("exceeded your current quota")
    {
        return FailureKind::QuotaExhausted;
    }
    if status == Some(429)
        || code == Some("rate_limit_exceeded")
        || reason.contains("too many requests")
        || reason.contains("rate limit")
        || reason.contains("http 429")
    {
        return FailureKind::RateLimit {
            retry_after_ms: retry_after_ms(error),
        };
    }
    match code {
        Some("timeout") => FailureKind::Timeout,
        Some("sandbox_denied") => FailureKind::SandboxDenied,
        Some("schema_invalid") => FailureKind::SchemaInvalid,
        _ => FailureKind::Generic,
    }
}

pub(crate) fn retryable(error: &Value, reason: &str, kind: FailureKind) -> bool {
    match kind {
        FailureKind::Budget
        | FailureKind::QuotaExhausted
        | FailureKind::SandboxDenied
        | FailureKind::SchemaInvalid => {
            return false;
        }
        FailureKind::RateLimit { .. } | FailureKind::Timeout => return true,
        FailureKind::Generic => {}
    }
    if error
        .get("status")
        .or_else(|| error.get("status_code"))
        .and_then(|status| status.as_u64().or_else(|| status.as_str()?.parse().ok()))
        .is_some_and(|status| (500..=599).contains(&status))
    {
        return true;
    }
    if matches!(
        error.get("code").and_then(Value::as_str),
        Some("server_error" | "temporarily_unavailable" | "overloaded")
    ) {
        return true;
    }
    let reason = reason.to_ascii_lowercase();
    reason.contains("overloaded")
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
            effective_model: None,
            effective_effort: None,
            session_id: value
                .get("thread_id")
                .and_then(Value::as_str)
                .map(str::to_owned),
        }),
        "turn.started" => ParsedLine::Event(AgentEvent::Heartbeat),
        "turn.completed" => {
            let tokens = value.get("usage").and_then(parse_usage);
            ParsedLine::Completed { tokens }
        }
        "turn.failed" => {
            let error = value.get("error").unwrap_or(&Value::Null);
            let reason = message(error);
            let kind = failure_kind(error, &reason);
            ParsedLine::Failure {
                retryable: retryable(error, &reason, kind),
                reason,
                kind,
            }
        }
        "error" => ParsedLine::Ignored(IgnoreReason::Diagnostic(message(&value))),
        "item.started" | "item.updated" | "item.completed" => item(kind, &value),
        _ => ParsedLine::Ignored(IgnoreReason::UnknownType(kind.into())),
    }
}
