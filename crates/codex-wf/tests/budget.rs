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
                usage: wf_core::TokenUsage::from_counts(4, 3),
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

fn cached_plan() -> FakePlan {
    let mut fixture = plan(false);
    fixture.events.push(serde_json::from_value(json!({
        "type":"tokens","input":11,"cached_input":8,"cache_write_input":1,"output":3,"reasoning_output":2
    })).unwrap());
    fixture
}

#[tokio::test]
async fn budget_effective_mode_excludes_cached_input_tokens() {
    let root = tempfile::tempdir().unwrap();
    let cfg = runner::RunConfig::new(root.path().into(), Value::Null, Some(10));
    let source = "export const meta={name:'cache',description:'test'}; await agent('one'); const spent=budget.spent(); const second=await agent('two'); return {spent,second,usage:budget.usage()};";
    let dir = commands::prepare_run(root.path(), source, &cfg).unwrap();
    let backend = Arc::new(FakeBackend::new(vec![cached_plan(), plan(false)]));
    let output = runner::execute(dir, backend.clone()).await.unwrap();
    assert_eq!(output.status, RunStatus::Completed);
    assert_eq!(output.result["spent"], 6);
    assert_eq!(output.result["second"], "done");
    assert_eq!(output.result["usage"]["effectiveTotal"], 6);
    assert_eq!(output.result["usage"]["grossTotal"], 14);
}

#[tokio::test]
async fn result_envelope_reports_cached_uncached_output_and_reasoning_breakdown() {
    let root = tempfile::tempdir().unwrap();
    let cfg = runner::RunConfig::new(root.path().into(), Value::Null, Some(10));
    let source = "export const meta={name:'usage',description:'test'}; return await agent('one');";
    let dir = commands::prepare_run(root.path(), source, &cfg).unwrap();
    let backend = Arc::new(FakeBackend::new(vec![cached_plan()]));
    runner::execute(dir.clone(), backend).await.unwrap();
    let envelope = result_envelope(&dir).unwrap();
    assert_eq!(
        envelope["tokens"]["usage"],
        json!({
            "input":11,"cachedInput":8,"uncachedInput":3,"cacheWriteInput":1,
            "output":3,"reasoningOutput":2,"effectiveTotal":6,"grossTotal":14
        })
    );
    assert_eq!(envelope["budget"]["mode"], "effective");
    assert_eq!(envelope["budget"]["spentKnown"], 6);
    assert_eq!(envelope["budget"]["remaining"], 4);
}

#[tokio::test]
async fn explicit_gross_mode_is_persisted_across_resume() {
    let root = tempfile::tempdir().unwrap();
    let request: RunWorkflowRequest = serde_json::from_value(json!({
        "script":"export const meta={name:'gross',description:'test'}; await agent('one'); return {spent:budget.spent(), next:await agent.try('two')};",
        "cwd":root.path(),"budget":10,"budget_mode":"gross"
    })).unwrap();
    let prepared = inspect_workflow(root.path(), request).unwrap();
    assert!(prepared.preview.contains("Budget mode: gross"));
    let id = prepared.launch(|_| Ok(42)).unwrap();
    let dir = commands::select_run(root.path(), Some(&id)).unwrap();
    let backend = Arc::new(FakeBackend::new(vec![cached_plan()]));
    let output = runner::execute(dir.clone(), backend).await.unwrap();
    assert_eq!(output.result["spent"], 14);
    assert_eq!(output.result["next"]["reason"], "budget");
    let restored = result_envelope(&dir).unwrap();
    assert_eq!(restored["budget"]["mode"], "gross");
    assert_eq!(restored["budget"]["spentKnown"], 14);
    let backend = Arc::new(FakeBackend::new(vec![]));
    assert_eq!(runner::execute(dir, backend.clone()).await.unwrap(), output);
    assert_eq!(backend.requests().unwrap().len(), 0);
}
