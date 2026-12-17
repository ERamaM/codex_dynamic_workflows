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

const RESET_KEYS: [(&str, bool); 12] = [
    ("reset_utc_ms", true),
    ("resetUtcMs", true),
    ("reset_at_ms", true),
    ("resetAtMs", true),
    ("resets_at_ms", true),
    ("resetsAtMs", true),
    ("reset_ms", true),
    ("resetsAt", false),
    ("resets_at", false),
    ("resetAt", false),
    ("reset_at", false),
    ("reset_utc", false),
];

fn parse_digits(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let shifted = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * shifted + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn fraction_ms(digits: &str) -> Option<u64> {
    let bytes = digits.as_bytes();
    let mut value = 0_u64;
    for index in 0..3 {
        let digit = bytes.get(index).map_or(0, |byte| u64::from(byte - b'0'));
        value = value.checked_mul(10)?.checked_add(digit)?;
    }
    Some(value)
}

fn parse_rfc3339_utc_ms(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let year = i64::try_from(parse_digits(text.get(0..4)?)?).ok()?;
    let month = i64::try_from(parse_digits(text.get(5..7)?)?).ok()?;
    let day = i64::try_from(parse_digits(text.get(8..10)?)?).ok()?;
    let hour = parse_digits(text.get(11..13)?)?;
    let minute = parse_digits(text.get(14..16)?)?;
    let second = parse_digits(text.get(17..19)?)?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let suffix = text.get(19..)?;
    let (millis, zone) = if let Some(rest) = suffix.strip_prefix('.') {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let fraction = fraction_ms(rest.get(..digits)?)?;
        (fraction, rest.get(digits..)?)
    } else {
        (0, suffix)
    };
    if !matches!(zone, "Z" | "z" | "+00:00" | "-00:00") {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let seconds = days
        .checked_mul(86_400)?
        .checked_add(i64::try_from(hour * 3600 + minute * 60 + second).ok()?)?;
    u64::try_from(seconds)
        .ok()?
        .checked_mul(1000)?
        .checked_add(millis)
}

fn numeric_reset_ms(value: u64, explicit_ms: bool) -> Option<u64> {
    if explicit_ms {
        return Some(value);
    }
    if value >= 100_000_000_000 {
        Some(value)
    } else if value >= 100_000_000 {
        value.checked_mul(1000)
    } else {
        None
    }
}

fn reset_value_ms(value: &Value, explicit_ms: bool) -> Option<u64> {
    if let Some(number) = value.as_u64() {
        return numeric_reset_ms(number, explicit_ms);
    }
    let text = value.as_str()?.trim();
    if let Ok(number) = text.parse::<u64>() {
        return numeric_reset_ms(number, explicit_ms);
    }
    parse_rfc3339_utc_ms(text)
}

fn find_reset_ms(value: &Value, depth: u8) -> Option<u64> {
    const NESTED: [&str; 5] = ["details", "data", "error", "metadata", "additionalDetails"];
    if depth == 0 {
        return None;
    }
    let object = value.as_object()?;
    for (key, explicit_ms) in RESET_KEYS {
        if let Some(found) = object
            .get(key)
            .and_then(|value| reset_value_ms(value, explicit_ms))
        {
            return Some(found);
        }
    }
    NESTED.iter().find_map(|key| {
        object
            .get(*key)
            .and_then(|value| find_reset_ms(value, depth - 1))
    })
}

fn structured_reset_utc_ms(error: &Value) -> Option<u64> {
    find_reset_ms(error, 5)
}

fn status_code(error: &Value) -> Option<u64> {
    error
        .get("status")
        .or_else(|| error.get("status_code"))
        .and_then(|status| status.as_u64().or_else(|| status.as_str()?.parse().ok()))
}

fn is_authentication(code: Option<&str>, status: Option<u64>, reason: &str) -> bool {
    status == Some(401)
        || matches!(
            code,
            Some(
                "authentication_error"
                    | "authentication_failed"
                    | "invalid_api_key"
                    | "invalid_authentication"
                    | "unauthenticated"
                    | "unauthorized"
            )
        )
        || reason.contains("authentication failed")
        || reason.contains("invalid api key")
        || reason.contains("unauthorized")
        || reason.contains("http 401")
}

fn is_balance_exhausted(code: Option<&str>, status: Option<u64>, reason: &str) -> bool {
    status == Some(402)
        || matches!(
            code,
            Some(
                "insufficient_balance"
                    | "balance_exhausted"
                    | "insufficient_funds"
                    | "billing_hard_limit_reached"
                    | "billing_not_active"
                    | "payment_required"
            )
        )
        || reason.contains("insufficient balance")
        || reason.contains("balance exhausted")
        || reason.contains("insufficient funds")
        || reason.contains("payment required")
        || reason.contains("billing hard limit")
        || reason.contains("credit balance")
}

fn is_usage_limit(code: Option<&str>, reason: &str) -> bool {
    matches!(
        code,
        Some("usage_limit_reached" | "usage_limit_exceeded" | "usageLimitExceeded")
    ) || reason.contains("usage limit")
        || reason.contains("usage_limit")
}

fn is_quota_exhausted(code: Option<&str>, reason: &str) -> bool {
    matches!(
        code,
        Some("insufficient_quota" | "quota_exhausted" | "quota_exceeded")
    ) || reason.contains("insufficient_quota")
        || reason.contains("quota exhausted")
        || reason.contains("quota exceeded")
        || reason.contains("exceeded your current quota")
}

pub(crate) fn failure_kind(error: &Value, reason: &str) -> FailureKind {
    let code = error
        .get("code")
        .and_then(Value::as_str)
        .or_else(|| error.get("type").and_then(Value::as_str));
    let status = status_code(error);
    let reason = reason.to_ascii_lowercase();
    let reset = structured_reset_utc_ms(error);
    if is_authentication(code, status, &reason) {
        return FailureKind::Authentication;
    }
    if is_balance_exhausted(code, status, &reason) {
        return FailureKind::BalanceExhausted;
    }
    if is_usage_limit(code, &reason) || is_quota_exhausted(code, &reason) {
        return reset.map_or(FailureKind::QuotaExhausted, |reset_utc_ms| {
            FailureKind::UsageLimit { reset_utc_ms }
        });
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
        | FailureKind::UsageLimit { .. }
        | FailureKind::Authentication
        | FailureKind::BalanceExhausted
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
