#![allow(clippy::unwrap_used)] // Test fixtures and assertions only.
use codex_wf::{
    commands::prepare_run,
    notify::{FinishNotifier, Notice},
    runner::{RunConfig, execute_with_notifier},
};
use std::sync::Arc;
use wf_core::{RunStatus, fake::FakeBackend};
use wf_store::RunDir;
#[derive(Debug)]
struct FailingNotifier;
impl FinishNotifier for FailingNotifier {
    fn notify(&self, _: &RunDir, _: &Notice) -> Result<(), String> {
        Err("notification transport failed".into())
    }
}
#[test]
fn notification_contains_run_id_and_status_only() {
    let notice = Notice::new(
        "run-safe",
        &RunStatus::Failed {
            message: "private result and prompt must stay out".into(),
        },
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(notice).unwrap(),
        serde_json::json!({"runId":"run-safe","status":"failed"})
    );
}
#[tokio::test]
async fn notification_failure_does_not_fail_run() {
    let root = tempfile::tempdir().unwrap();
    let dir = prepare_run(
        root.path(),
        "export const meta={name:'notify',description:'notification failure'}; return {answer:42};",
        &RunConfig::new(root.path().into(), serde_json::Value::Null, None),
    )
    .unwrap();
    let output = execute_with_notifier(
        dir.clone(),
        Arc::new(FakeBackend::new(vec![])),
        &FailingNotifier,
    )
    .await
    .unwrap();
    assert_eq!(output.status, RunStatus::Completed);
    assert_eq!(output.result, serde_json::json!({"answer":42}));
    assert_eq!(codex_wf::runner::status(&dir).unwrap().status, "completed");
    assert!(dir.path().join("notification-error.json").is_file());
    assert_eq!(
        codex_wf::mcp::result_envelope(&dir).unwrap()["notification"]["automatic"].as_bool(),
        Some(false)
    );
}
