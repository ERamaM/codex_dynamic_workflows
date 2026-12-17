use crate::{AgentSpec, SandboxMode, agent_key, default_concurrency};
use serde_json::json;

#[test]
fn agent_key_uses_u64_length_prefix_preserving_existing_digest() {
    assert_eq!(
        agent_key(&AgentSpec::new("review"), 0).0,
        "28a15e53586c75caf694c4c5d9f333a9f790c4c6f1bdd1a5aeba3cf035eda7ed"
    );
}

#[test]
fn changing_definition_changes_key() {
    let mut spec = AgentSpec::new("review");
    let original = agent_key(&spec, 0);
    spec.resolved_type = Some(crate::ResolvedAgentType {
        digest: "first".into(),
        ..Default::default()
    });
    let first = agent_key(&spec, 0);
    assert_ne!(first, original);
    spec.resolved_type.as_mut().unwrap().digest = "second".into();
    assert_ne!(agent_key(&spec, 0), first);
}

#[test]
fn agent_key_ignores_display_fields() {
    let original = AgentSpec::new("Review a file");
    let mut displayed = original.clone();
    displayed.label = Some("A label".into());
    displayed.phase = Some("Review".into());
    displayed.stall_ms = Some(500);
    assert_eq!(agent_key(&original, 0), agent_key(&displayed, 0));
}

#[test]
fn agent_key_changes_with_prompt_schema_sandbox_and_occurrence() {
    let original = AgentSpec::new("Review a file");
    let key = agent_key(&original, 0);
    let mut changed = original.clone();
    changed.prompt.push('!');
    assert_ne!(key, agent_key(&changed, 0));
    changed = original.clone();
    changed.schema = Some(json!({"type":"object"}));
    assert_ne!(key, agent_key(&changed, 0));
    changed = original.clone();
    changed.sandbox = SandboxMode::WorkspaceWrite;
    assert_ne!(key, agent_key(&changed, 0));
    assert_ne!(key, agent_key(&original, 1));
    changed = original.clone();
    changed.model = Some("a-different-model".into());
    assert_ne!(key, agent_key(&changed, 0));
    changed = original.clone();
    changed.effort = Some("high".into());
    assert_ne!(key, agent_key(&changed, 0));
}

#[test]
fn agent_key_is_order_independent_for_schema_keys() {
    let mut a = AgentSpec::new("Review");
    a.schema = Some(
        serde_json::from_str(
            r#"{"properties":{"b":{"type":"string"},"a":{"type":"number"}},"type":"object"}"#,
        )
        .unwrap(),
    );
    let mut b = a.clone();
    b.schema = Some(
        serde_json::from_str(
            r#"{"type":"object","properties":{"a":{"type":"number"},"b":{"type":"string"}}}"#,
        )
        .unwrap(),
    );
    assert_eq!(agent_key(&a, 0), agent_key(&b, 0));
}

#[test]
fn default_concurrency_respects_cpu_headroom() {
    for (cpus, expected) in [(0, 1), (1, 1), (2, 1), (3, 1), (8, 6), (32, 6)] {
        assert_eq!(default_concurrency(cpus), expected);
    }
}

#[test]
fn sandbox_rejects_unknown_and_unrestricted_modes() {
    assert!(serde_json::from_str::<SandboxMode>(r#""danger-full-access""#).is_err());
    assert!(serde_json::from_str::<SandboxMode>(r#""unknown""#).is_err());
    assert_eq!(
        serde_json::to_value(SandboxMode::ReadOnly).unwrap(),
        json!("read-only")
    );
}

#[test]
fn legacy_agent_failure_deserializes_without_a_kind() {
    let stored = serde_json::json!({"type":"failed","reason":"fixture","retryable":false});
    let outcome: crate::AgentOutcome = serde_json::from_value(stored.clone()).unwrap();
    assert!(matches!(
        outcome,
        crate::AgentOutcome::Failed {
            kind: crate::FailureKind::Generic,
            ..
        }
    ));
    assert_eq!(serde_json::to_value(outcome).unwrap(), stored);
}

#[test]
fn old_tokens_event_without_cached_fields_still_deserializes() {
    let old = serde_json::json!({"type":"tokens","input":11,"output":3});
    let event: crate::AgentEvent = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(event).unwrap(), old);
}

#[test]
fn new_tokens_event_preserves_cached_and_reasoning_breakdown() {
    let observed = serde_json::json!({"type":"tokens","input":11,"output":3,"cached_input":8,"cache_write_input":1,"reasoning_output":2});
    let event: crate::AgentEvent = serde_json::from_value(observed.clone()).unwrap();
    assert_eq!(serde_json::to_value(event).unwrap(), observed);
}

#[test]
fn agent_control_commands_require_generation_and_use_snake_case() {
    let inspect: crate::ControlCommand =
        serde_json::from_value(json!({"command":"inspect_agent","id":"agent-1","generation":2}))
            .unwrap();
    assert_eq!(
        inspect,
        crate::ControlCommand::InspectAgent {
            id: "agent-1".into(),
            generation: 2
        }
    );
    let steer: crate::ControlCommand = serde_json::from_value(
        json!({"command":"steer_agent","id":"agent-1","generation":1,"message":"focus"}),
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(&steer).unwrap(),
        json!({"command":"steer_agent","id":"agent-1","generation":1,"message":"focus"})
    );
    assert!(
        serde_json::from_value::<crate::ControlCommand>(
            json!({"command":"stop_agent","id":"agent-1"})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<crate::ControlCommand>(
            json!({"command":"restart_agent","id":"agent-1","generation":1,"unexpected":true})
        )
        .is_err()
    );
}

#[test]
fn steer_message_validation_and_debug_redact_content() {
    assert!(crate::validate_steer_message("").is_err());
    assert!(crate::validate_steer_message(&"x".repeat(8193)).is_err());
    assert!(crate::validate_steer_message(&"x".repeat(8192)).is_ok());
    let (reply, _receiver) = tokio::sync::oneshot::channel();
    let request = crate::SteerRequest {
        message: "private instruction".into(),
        reply,
    };
    let debug = format!("{request:?}");
    assert!(!debug.contains("private instruction"));
    assert!(debug.contains("redacted"));
    let command = crate::ControlCommand::SteerAgent {
        id: "agent-1".into(),
        generation: 1,
        message: "private instruction".into(),
    };
    assert!(!format!("{command:?}").contains("private instruction"));
    assert_eq!(
        serde_json::to_value(crate::SteerReceipt::Rejected).unwrap(),
        json!("rejected")
    );
}

#[test]
fn control_audit_round_trips_through_reserved_host_read_without_text() {
    let audit = crate::ControlAudit {
        agent_id: "agent-1".into(),
        generation: 3,
        action: "steer".into(),
        message_sha256: Some("a".repeat(64)),
        receipt: "accepted".into(),
    };
    let read = audit.to_host_read().unwrap();
    assert_eq!(read.occurrence, 0);
    let serialized = serde_json::to_string(&read).unwrap();
    assert!(!serialized.contains("private"));
    assert_eq!(
        crate::ControlAudit::from_host_read(&read).unwrap(),
        Some(audit)
    );
    let mut corrupted = read.clone();
    corrupted.key = "b".repeat(64);
    assert!(crate::ControlAudit::from_host_read(&corrupted).is_err());
}

#[test]
fn agent_status_json_uses_camel_case_can_steer() {
    let status = crate::AgentStatus {
        id: "agent-1".into(),
        generation: 1,
        state: "running".into(),
        phase: None,
        activity: Some("tool_call".into()),
        can_steer: true,
        reason: None,
    };
    let value = serde_json::to_value(&status).unwrap();
    assert_eq!(value["canSteer"], json!(true));
    assert_eq!(value["generation"], json!(1));
    let response = crate::SteerResponse {
        agent: status,
        status: crate::SteerReceipt::Accepted,
    };
    let value = serde_json::to_value(response).unwrap();
    assert_eq!(value["status"], json!("accepted"));
    assert_eq!(value["id"], json!("agent-1"));
}
