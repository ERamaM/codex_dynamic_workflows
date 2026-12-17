use crate::{IgnoreReason, ParsedLine, parse_event_line};
use wf_core::{AgentEvent, ToolStatus};

#[test]
fn simple_fixture_gives_started_final_and_usage() {
    let events: Vec<_> = include_str!("../tests/fixtures/windows/exec-simple.jsonl")
        .lines()
        .map(parse_event_line)
        .collect();
    assert!(events.iter().any(|line| matches!(
        line,
        ParsedLine::Event(AgentEvent::Started {
            effective_model: None,
            effective_effort: None,
            session_id: Some(_)
        })
    )));
    assert!(
        events
            .iter()
            .any(|line| matches!(line,ParsedLine::Final(text) if text=="OK"))
    );
    assert!(events.iter().any(|line| matches!(
        line,
        ParsedLine::Completed {
            tokens: Some(wf_core::TokenUsage {
                input: 14_370,
                output: 5,
                ..
            })
        }
    )));
}

#[test]
fn tool_fixture_gives_tool_call() {
    let events: Vec<_> = include_str!("../tests/fixtures/windows/exec-mcp-tool.jsonl")
        .lines()
        .map(parse_event_line)
        .collect();
    assert!(events.iter().any(|line|matches!(line,ParsedLine::Event(AgentEvent::ToolCall{name,status:ToolStatus::InProgress,..}) if name=="m0-probe.ping")));
    assert!(events.iter().any(|line| matches!(
        line,
        ParsedLine::Event(AgentEvent::ToolCall {
            status: ToolStatus::Failed,
            ..
        })
    )));
}

#[test]
fn failed_fixture_gives_failure() {
    assert!(
        include_str!("../tests/fixtures/windows/exec-failed.jsonl")
            .lines()
            .any(|line| matches!(
                parse_event_line(line),
                ParsedLine::Failure {
                    retryable: false,
                    ..
                }
            ))
    );
    assert!(include_str!("../tests/fixtures/linux/exec-simple.jsonl").lines().any(|line|matches!(parse_event_line(line),ParsedLine::Failure{ref reason,retryable:false,..} if reason.contains("token"))));
}

#[test]
fn structured_rate_limit_is_retryable() {
    // M0 did not observe a real 429; this is a synthetic protocol unit case.
    let line = r#"{"type":"turn.failed","error":{"code":"rate_limit_exceeded","message":"rate limited","status":429,"retry_after":1.25}}"#;
    assert!(matches!(
        parse_event_line(line),
        ParsedLine::Failure {
            retryable: true,
            kind: wf_core::FailureKind::RateLimit {
                retry_after_ms: Some(1250)
            },
            ..
        }
    ));
    let invalid = r#"{"type":"turn.failed","error":{"message":"Unsupported model 429"}}"#;
    assert!(matches!(
        parse_event_line(invalid),
        ParsedLine::Failure {
            retryable: false,
            ..
        }
    ));
}

#[test]
fn unknown_event_and_non_json_are_ignored() {
    assert!(matches!(
        parse_event_line(r#"{"type":"future.event","field":1}"#),
        ParsedLine::Ignored(IgnoreReason::UnknownType(_))
    ));
    assert_eq!(
        parse_event_line("not JSON"),
        ParsedLine::Ignored(IgnoreReason::NonJson)
    );
    assert!(matches!(
        parse_event_line(r#"{"type":"item.completed"}"#),
        ParsedLine::Ignored(IgnoreReason::MalformedKnownType(_))
    ));
}

#[test]
fn completion_without_token_data_is_explicit() {
    assert_eq!(
        parse_event_line(r#"{"type":"turn.completed"}"#),
        ParsedLine::Completed { tokens: None }
    );
}
#[test]
fn events_captures_mcp_error_detail_and_caps_command_name() {
    let line = serde_json::json!({"type":"item.completed","item":{"type":"mcp_tool_call","tool":"read","server":"fixture","status":"failed","error":{"message":"fixture missing"}}});
    let parsed = crate::parse_event_line(&line.to_string());
    assert!(
        matches!(parsed, crate::ParsedLine::Event(wf_core::AgentEvent::ToolCall { detail: Some(detail), .. }) if detail.output_tail.as_deref() == Some("fixture missing"))
    );
    let line = serde_json::json!({"type":"item.completed","item":{"type":"command_execution","command":"界".repeat(900)}});
    let parsed = crate::parse_event_line(&line.to_string());
    assert!(
        matches!(parsed, crate::ParsedLine::Event(wf_core::AgentEvent::ToolCall { name, .. }) if name.len() <= 1024)
    );
}

#[test]
fn insufficient_quota_takes_precedence_over_transient_429() {
    let line = r#"{"type":"turn.failed","error":{"code":"insufficient_quota","status":429,"message":"Quota exhausted"}}"#;
    assert!(matches!(
        parse_event_line(line),
        ParsedLine::Failure {
            retryable: false,
            ..
        }
    ));
}

#[test]
fn usage_limit_uses_only_structured_absolute_utc_reset() {
    let line = r#"{"type":"turn.failed","error":{"code":"usage_limit_reached","message":"usage limit reached","reset_utc_ms":1790000000000}}"#;
    assert!(matches!(
        parse_event_line(line),
        ParsedLine::Failure {
            retryable: false,
            kind: wf_core::FailureKind::UsageLimit {
                reset_utc_ms: 1_790_000_000_000
            },
            ..
        }
    ));
    let seconds = r#"{"type":"turn.failed","error":{"code":"usage_limit_reached","details":{"resets_at":1790000000}}}"#;
    assert!(matches!(
        parse_event_line(seconds),
        ParsedLine::Failure {
            kind: wf_core::FailureKind::UsageLimit {
                reset_utc_ms: 1_790_000_000_000
            },
            ..
        }
    ));
    let message_only = r#"{"type":"turn.failed","error":{"code":"usage_limit_reached","message":"resets at 2026-12-18T00:00:00Z (1790000000000)"}}"#;
    assert!(matches!(
        parse_event_line(message_only),
        ParsedLine::Failure {
            retryable: false,
            kind: wf_core::FailureKind::QuotaExhausted,
            ..
        }
    ));
}

#[test]
fn authentication_and_balance_exhaustion_are_distinct() {
    let auth = r#"{"type":"turn.failed","error":{"status":401,"message":"Unauthorized"}}"#;
    assert!(matches!(
        parse_event_line(auth),
        ParsedLine::Failure {
            retryable: false,
            kind: wf_core::FailureKind::Authentication,
            ..
        }
    ));
    let balance = r#"{"type":"turn.failed","error":{"code":"insufficient_balance","message":"Insufficient balance"}}"#;
    assert!(matches!(
        parse_event_line(balance),
        ParsedLine::Failure {
            retryable: false,
            kind: wf_core::FailureKind::BalanceExhausted,
            ..
        }
    ));
    let unknown = r#"{"type":"turn.failed","error":{"message":"unexpected provider response"}}"#;
    assert!(matches!(
        parse_event_line(unknown),
        ParsedLine::Failure {
            kind: wf_core::FailureKind::Generic,
            ..
        }
    ));
}

#[test]
fn events_parser_extracts_cached_and_reasoning_tokens_from_real_fixtures() {
    let source = include_str!("../tests/fixtures/windows/exec-tool.jsonl");
    let parsed = source
        .lines()
        .find_map(|line| match parse_event_line(line) {
            ParsedLine::Completed { tokens } => tokens,
            _ => None,
        })
        .unwrap();
    assert_eq!(
        parsed,
        wf_core::TokenUsage {
            input: 54_924,
            cached_input: 40_192,
            cache_write_input: 0,
            output: 112,
            reasoning_output: 9
        }
    );
}
