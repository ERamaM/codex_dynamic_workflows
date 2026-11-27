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
