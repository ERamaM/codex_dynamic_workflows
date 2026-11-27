#![allow(clippy::unwrap_used)] // Disposable run fixtures and acceptance assertions only.
use codex_wf::{commands::prepare_run, mcp::wait_for_result, runner::RunConfig};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use wf_core::{
    AgentOutcome,
    fake::{FakeBackend, FakePlan},
};

fn prepare(root: &std::path::Path) -> wf_store::RunDir {
    prepare_run(root, "export const meta={name:'completion',description:'return result'};return await agent('one');", &RunConfig::new(root.into(), Value::Null, None)).unwrap()
}

#[tokio::test]
async fn wait_returns_the_durable_result_without_another_user_query() {
    let root = tempfile::tempdir().unwrap();
    let dir = prepare(root.path());
    let id = codex_wf::commands::run_id(&dir).unwrap();
    let backend = Arc::new(FakeBackend::new(vec![FakePlan {
        delay: Duration::from_millis(40),
        events: vec![],
        outcome: AgentOutcome::Completed {
            text: "four".into(),
            value: None,
            worktree: None,
        },
    }]));
    let (output, result) = tokio::join!(
        codex_wf::runner::execute(dir.clone(), backend.clone()),
        wait_for_result(root.path(), &id, Duration::from_secs(1)),
    );
    output.unwrap();
    let result = result.unwrap();
    assert_eq!(result["status"], "completed");
    assert_eq!(result["result"], json!("four"));
    assert_eq!(result["wait"]["terminal"], true);
    assert_eq!(result["wait"]["timedOut"], false);
    assert_eq!(backend.requests().unwrap().len(), 1);
    assert!(dir.result_path().is_file());
}

#[tokio::test]
async fn wait_timeout_does_not_stop_or_restart_the_live_workflow() {
    let root = tempfile::tempdir().unwrap();
    let dir = prepare(root.path());
    let id = codex_wf::commands::run_id(&dir).unwrap();
    let backend = Arc::new(FakeBackend::new(vec![FakePlan {
        delay: Duration::from_secs(60),
        events: vec![],
        outcome: AgentOutcome::Stopped,
    }]));
    let observe = async {
        tokio::time::timeout(Duration::from_secs(3), async {
            while backend.active() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let result = wait_for_result(root.path(), &id, Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(result["status"], "running");
        assert_eq!(result["wait"]["terminal"], false);
        assert_eq!(result["wait"]["timedOut"], false);
        assert_eq!(backend.active(), 1);
        assert!(
            tokio::time::timeout(
                Duration::from_millis(10),
                wait_for_result(root.path(), &id, Duration::from_secs(1))
            )
            .await
            .is_err()
        );
        assert_eq!(backend.active(), 1);
        codex_wf::control::send(&dir, &wf_core::ControlCommand::Stop)
            .await
            .unwrap();
    };
    let (output, ()) = tokio::join!(
        codex_wf::runner::execute(dir.clone(), backend.clone()),
        observe
    );
    assert_eq!(output.unwrap().status, wf_core::RunStatus::Stopped);
    assert_eq!(backend.requests().unwrap().len(), 1);
    let result = wait_for_result(root.path(), &id, Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(result["status"], "stopped");
    assert_eq!(result["wait"]["terminal"], true);
}

#[tokio::test]
async fn wait_never_starts_a_prepared_run_and_has_a_bounded_timeout() {
    let root = tempfile::tempdir().unwrap();
    let dir = prepare(root.path());
    let id = codex_wf::commands::run_id(&dir).unwrap();
    let result = wait_for_result(root.path(), &id, Duration::from_secs(1))
        .await
        .unwrap();
    assert_eq!(result["status"], "prepared");
    assert_eq!(result["wait"]["reason"], "not-started");
    assert_eq!(result["wait"]["timedOut"], false);
    assert!(!dir.events_path().exists());
    assert!(
        wait_for_result(root.path(), &id, Duration::from_secs(51))
            .await
            .is_err()
    );
    assert!(
        wait_for_result(root.path(), "../outside", Duration::ZERO)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn wait_returns_failed_and_interrupted_states_without_claiming_success() {
    let root = tempfile::tempdir().unwrap();
    let dir = prepare(root.path());
    let id = codex_wf::commands::run_id(&dir).unwrap();
    let mut state = codex_wf::runner::status(&dir).unwrap();
    state.status = "running".into();
    state.pid = Some(1); // No kernel lease: the stored PID must never be used to revive or kill anything.
    state.save(&dir).unwrap();
    let result = wait_for_result(root.path(), &id, Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(result["status"], "interrupted");
    assert_eq!(result["wait"]["terminal"], true);
    let backend = Arc::new(FakeBackend::new(vec![]));
    std::fs::write(
        dir.script_path(),
        "export const meta={name:'completion',description:'failure'};throw Error('broken');",
    )
    .unwrap();
    codex_wf::runner::execute(dir, backend).await.unwrap();
    let result = wait_for_result(root.path(), &id, Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(result["status"], "failed");
    assert_eq!(result["wait"]["terminal"], true);
}

#[test]
fn direct_prepare_announces_the_required_return_path() {
    let root = tempfile::tempdir().unwrap();
    let prepared = codex_wf::mcp::inspect_workflow(root.path(), serde_json::from_value(json!({"cwd":root.path(),"script":"export const meta={name:'direct',description:'no push'};return 4;"})).unwrap()).unwrap();
    assert!(prepared.preview.contains("workflow_wait"));
    assert!(prepared.preview.contains("no automatic"));
    assert!(
        codex_wf::mcp::McpServer::new(root.path().into())
            .tool_names()
            .contains(&"workflow_wait".into())
    );
}

#[tokio::test]
async fn workflow_wait_zero_returns_snapshot_without_timed_out_true() {
    let root = tempfile::tempdir().unwrap();
    let dir = prepare(root.path());
    let id = codex_wf::commands::run_id(&dir).unwrap();
    let response = wait_for_result(root.path(), &id, Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(
        response["wait"],
        json!({"terminal":false,"timedOut":false,"snapshot":true,"reason":"not-started"})
    );
}

#[tokio::test]
async fn workflow_wait_respects_starting_grace_window_without_false_not_started() {
    let root = tempfile::tempdir().unwrap();
    let dir = prepare_run(
        root.path(),
        "export const meta={name:'startup',description:'fixture startup'};return 4;",
        &RunConfig::new(root.path().into(), Value::Null, None),
    )
    .unwrap();
    let id = codex_wf::commands::run_id(&dir).unwrap();
    std::fs::write(dir.path().join("starting.json"), "{}").unwrap();
    let run = async {
        tokio::time::sleep(Duration::from_millis(40)).await;
        codex_wf::runner::execute(dir, Arc::new(FakeBackend::new(vec![])))
            .await
            .unwrap()
    };
    let (result, _) = tokio::join!(
        wait_for_result(root.path(), &id, Duration::from_secs(1)),
        run
    );
    let result = result.unwrap();
    assert_eq!(result["wait"]["terminal"], true, "{result}");
    assert_eq!(result["result"], 4);
}
