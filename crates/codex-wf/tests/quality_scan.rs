#![allow(clippy::unwrap_used)] // QuickJS regressions with FakeBackend; no processes, models or network.
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use wf_core::{
    AgentOutcome, AgentSpec, Limits, RunStatus,
    fake::{FakeBackend, FakePlan},
};
use wf_engine::{RunInput, RunOutput, Scheduler, parse_script, run_workflow};

async fn run(args: Value, fails: bool) -> (RunOutput, Vec<AgentSpec>) {
    let report = json!({
        "assessment":"good", "summary":"Synthetic test report", "filesInspected":[],
        "areasNotInspected":[], "commandsExecuted":[], "strengths":[], "priorities":[], "findings":[],
    });
    let outcome = if fails {
        AgentOutcome::Failed {
            reason: "test failure".into(),
            kind: wf_core::FailureKind::Generic,
            retryable: false,
        }
    } else {
        AgentOutcome::Completed {
            text: report.to_string(),
            value: Some(report),
            worktree: None,
        }
    };
    let backend = Arc::new(FakeBackend::new(vec![FakePlan {
        delay: Duration::ZERO,
        events: vec![],
        outcome,
    }]));
    let scheduler = Arc::new(Scheduler::new(backend.clone(), Limits::default(), None).unwrap());
    let output = run_workflow(
        RunInput {
            root_identity: None,
            script: parse_script(include_str!("../../../examples/quality-scan-luna-v2.js"))
                .unwrap(),
            args,
            budget_total: None,
            limits: Limits::default(),
        },
        scheduler,
    )
    .await;
    (output, backend.requests().unwrap())
}

#[tokio::test]
async fn missing_quality_scan_arguments_keep_inspection_limits_unset() {
    for args in [Value::Null, json!({})] {
        let (output, requests) = run(args, false).await;
        assert_eq!(output.status, RunStatus::Completed);
        assert_eq!(output.result["status"], "reviewed-sample");
        assert_eq!(requests.len(), 1);
        assert!(!requests[0].prompt.contains("undefined"));
        assert!(!requests[0].prompt.contains("at most"));
    }
}

#[tokio::test]
async fn explicit_quality_scan_limits_are_independent_positive_integers() {
    for args in [
        json!({"maxToolCalls":9,"maxLinesPerTool":123}),
        json!({"maxToolCalls":9}),
        json!({"maxLinesPerTool":123}),
    ] {
        let (output, requests) = run(args.clone(), false).await;
        assert_eq!(output.status, RunStatus::Completed);
        assert_eq!(requests.len(), 1);
        let prompt = &requests[0].prompt;
        assert!(!prompt.contains("undefined"));
        assert_eq!(
            prompt.split_whitespace().any(|word| word == "9"),
            args.get("maxToolCalls").is_some()
        );
        assert_eq!(
            prompt.split_whitespace().any(|word| word == "123"),
            args.get("maxLinesPerTool").is_some()
        );
    }
}

#[tokio::test]
async fn invalid_quality_scan_arguments_fail_before_starting_an_agent() {
    let mut cases = vec![json!([]), json!("args"), json!(true), json!(42)];
    for field in ["maxToolCalls", "maxLinesPerTool"] {
        for value in [
            Value::Null,
            json!(0),
            json!(-1),
            json!(1.5),
            json!("9"),
            json!(true),
            json!(9_007_199_254_740_992_u64),
        ] {
            let mut args = serde_json::Map::new();
            args.insert(field.into(), value);
            cases.push(Value::Object(args));
        }
    }
    for args in cases {
        let (output, requests) = run(args.clone(), false).await;
        assert!(
            matches!(output.status, RunStatus::Failed { .. }),
            "{args}: {output:?}"
        );
        assert_eq!(requests, [] as [AgentSpec; 0]);
    }
}

#[tokio::test]
async fn missing_arguments_still_reach_the_incomplete_agent_failure_result() {
    let (output, requests) = run(Value::Null, true).await;
    assert_eq!(output.status, RunStatus::Completed);
    assert_eq!(output.result["status"], "incomplete");
    assert_eq!(output.result["report"], Value::Null);
    assert_eq!(requests.len(), 1);
}
