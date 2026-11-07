//! Protocol unit cases; only exec-activity.jsonl is a real captured execution.
#![allow(clippy::unwrap_used)] // Protocol fixtures and test assertions only.
use wf_codex::{ParsedLine, parse_event_line};
use wf_core::{ActivityKind, AgentEvent, ToolStatus};

fn item(kind: &str, fields: serde_json::Value) -> ParsedLine {
    let mut value = fields;
    value["type"] = kind.into();
    parse_event_line(&serde_json::json!({"type":"item.completed","item":value}).to_string())
}

#[test]
fn parses_activity_fixture() {
    let messages: Vec<_> = include_str!("fixtures/windows/exec-activity.jsonl")
        .lines()
        .filter_map(|line| match parse_event_line(line) {
            ParsedLine::Final(text) => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(messages.len(), 2);
    assert!(messages[1].starts_with("M8_ACTIVITY_DONE"));
    assert!(messages[1].contains("blocked"));
}

#[test]
fn reasoning_and_plan_are_optional_content_not_invented_heartbeats() {
    assert!(
        matches!(item("reasoning",serde_json::json!({"text":"summary"})),ParsedLine::Event(AgentEvent::Activity{kind:ActivityKind::Reasoning,text,..}) if text=="summary")
    );
    assert!(
        matches!(item("todo_list",serde_json::json!({"items":[{"text":"read","completed":true},{"text":"check","completed":false}]})),ParsedLine::Event(AgentEvent::Activity{kind:ActivityKind::Plan,text,..}) if text.contains("[x] read")&&text.contains("[ ] check"))
    );
    for fields in [
        serde_json::json!({}),
        serde_json::json!({"text":7}),
        serde_json::json!({"text":""}),
    ] {
        assert_eq!(
            item("reasoning", fields),
            ParsedLine::Event(AgentEvent::Heartbeat)
        );
    }
    assert_eq!(
        item("todo_list", serde_json::json!({"items":null})),
        ParsedLine::Event(AgentEvent::Heartbeat)
    );
}

#[test]
fn activity_is_truncated_on_char_boundary() {
    let text = "界".repeat(2000);
    let ParsedLine::Event(AgentEvent::Activity {
        text: bounded,
        truncated,
        ..
    }) = item("reasoning", serde_json::json!({"text":text}))
    else {
        unreachable!()
    };
    assert!(truncated);
    assert!(bounded.len() <= 4096);
    assert_eq!(bounded, "界".repeat(1365));
}

#[test]
fn command_output_keeps_tail_not_head() {
    let output = format!("HEAD{}TAIL", "界".repeat(2000));
    let ParsedLine::Event(AgentEvent::ToolCall {
        status,
        detail: Some(detail),
        ..
    }) = item(
        "command_execution",
        serde_json::json!({"command":"cargo test","exit_code":101,"aggregated_output":output}),
    )
    else {
        unreachable!()
    };
    assert_eq!(status, ToolStatus::Failed);
    assert_eq!(detail.exit_code, Some(101));
    let tail = detail.output_tail.unwrap();
    assert!(tail.ends_with("TAIL") && !tail.contains("HEAD") && tail.len() <= 4096);
    assert!(detail.truncated);
}

#[test]
fn file_changes_are_bounded_and_invalid_fields_are_ignored() {
    let changes: Vec<_> = (0..55)
        .map(|i| serde_json::json!({"path":format!("src/{i}.rs")}))
        .collect();
    let ParsedLine::Event(AgentEvent::ToolCall {
        detail: Some(detail),
        ..
    }) = item("file_change", serde_json::json!({"changes":changes}))
    else {
        unreachable!()
    };
    assert_eq!(detail.files.len(), 50);
    assert!(detail.truncated);
    assert!(matches!(
        item(
            "file_change",
            serde_json::json!({"changes":[{"path":false}]})
        ),
        ParsedLine::Event(AgentEvent::ToolCall { detail: None, .. })
    ));
}

#[test]
fn missing_tool_fields_yield_no_detail() {
    assert!(matches!(
        item(
            "command_execution",
            serde_json::json!({"command":"test","exit_code":"bad","aggregated_output":{},"changes":null})
        ),
        ParsedLine::Event(AgentEvent::ToolCall { detail: None, .. })
    ));
}

#[test]
fn old_tool_call_event_still_deserializes() {
    let event: AgentEvent =
        serde_json::from_str(r#"{"type":"tool_call","name":"old","status":"completed"}"#).unwrap();
    assert!(matches!(event, AgentEvent::ToolCall { detail: None, .. }));
    assert!(!serde_json::to_string(&event).unwrap().contains("detail"));
}

#[test]
fn instructions_precede_prompt_on_stdin() {
    let mut spec = wf_core::AgentSpec::new("Café \"quotes\"\nnext");
    spec.resolved_type = Some(wf_core::ResolvedAgentType {
        instructions: "Instrucción \"uno\"\nline".into(),
        ..Default::default()
    });
    let backend = wf_codex::CodexBackend {
        program: "unused".into(),
        cwd: "unused".into(),
        run_dir: "unused".into(),
    };
    let command = wf_codex::build_command(&backend, &spec, None);
    assert_eq!(
        command.stdin,
        format!("Instrucción \"uno\"\nline\n\n---\n\n{}", spec.prompt)
    );
    assert!(
        !command
            .args
            .iter()
            .any(|arg| arg.to_string_lossy().contains("Instrucción"))
    );
}
