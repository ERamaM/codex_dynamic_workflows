#![allow(clippy::unwrap_used)] // Controlled scripts, fake plans and test assertions only.
use codex_wf::{
    commands,
    mcp::{RunWorkflowRequest, inspect_workflow, result_envelope},
    runner,
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use wf_core::{
    AgentEvent, AgentOutcome, RunStatus,
    fake::{FakeBackend, FakePlan},
};

fn plan(known: bool) -> FakePlan {
    FakePlan {
        delay: Duration::ZERO,
        events: if known {
            vec![AgentEvent::Tokens {
                input: 4,
                output: 3,
            }]
        } else {
            vec![]
        },
        outcome: AgentOutcome::Completed {
            text: "done".into(),
            value: None,
            worktree: None,
        },
    }
}
#[tokio::test]
async fn budget_reaches_script() {
    let root = tempfile::tempdir().unwrap();
    let request: RunWorkflowRequest = serde_json::from_value(json!({"script":"export const meta={name:'budget',description:'budget path'}; return [budget.total,budget.remaining(),args.x];","cwd":root.path(),"budget":123,"args":{"x":42}})).unwrap();
    let prepared = inspect_workflow(root.path(), request).unwrap();
    assert!(prepared.preview.contains("Budget (tokens): 123"));
    let id = prepared.launch(|_| Ok(42)).unwrap();
    let dir = commands::select_run(root.path(), Some(&id)).unwrap();
    assert_eq!(runner::RunConfig::load(&dir).unwrap().budget, Some(123));
    let out = runner::execute(dir, Arc::new(FakeBackend::new(vec![])))
        .await
        .unwrap();
    assert_eq!(out.result, json!([123, 123, 42]));
}
#[tokio::test]
async fn budget_exhaustion_appears_in_result_envelope_even_without_another_agent() {
    let root = tempfile::tempdir().unwrap();
    let cfg = runner::RunConfig::new(root.path().into(), Value::Null, Some(5));
    let source = "export const meta={name:'budget',description:'last agent crosses budget'}; await agent('one'); return budget.remaining();";
    let dir = commands::prepare_run(root.path(), source, &cfg).unwrap();
    runner::execute(dir.clone(), Arc::new(FakeBackend::new(vec![plan(true)])))
        .await
        .unwrap();
    let envelope = result_envelope(&dir).unwrap();
    assert_eq!(envelope["budget"]["total"], 5);
    assert_eq!(envelope["budget"]["spentKnown"], 7);
    assert_eq!(envelope["budget"]["remaining"], 0);
    assert_eq!(envelope["budget"]["exhausted"], true);
    assert!(
        envelope["limits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str().unwrap().contains("token budget"))
    );
    let source = "export const meta={name:'budget',description:'blocks next agent'}; await agent('one'); await agent('two');";
    let dir = commands::prepare_run(root.path(), source, &cfg).unwrap();
    let backend = Arc::new(FakeBackend::new(vec![plan(true), plan(true)]));
    let out = runner::execute(dir, backend.clone()).await.unwrap();
    assert!(matches!(out.status, RunStatus::Failed { .. }));
    assert_eq!(backend.requests().unwrap().len(), 1);
}
#[tokio::test]
async fn missing_token_data_is_reported() {
    let root = tempfile::tempdir().unwrap();
    let cfg = runner::RunConfig::new(root.path().into(), Value::Null, Some(5));
    let source = "export const meta={name:'unknown',description:'unknown usage'}; return await agent('one');";
    let dir = commands::prepare_run(root.path(), source, &cfg).unwrap();
    runner::execute(dir.clone(), Arc::new(FakeBackend::new(vec![plan(false)])))
        .await
        .unwrap();
    let envelope = result_envelope(&dir).unwrap();
    assert!(envelope["tokens"]["total"].is_null());
    assert!(envelope["budget"]["remaining"].is_null());
    assert_eq!(envelope["budget"]["usageComplete"], false);
    assert!(
        envelope["limits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str().unwrap().contains("lower bound"))
    );
}
