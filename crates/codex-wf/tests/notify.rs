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
#[derive(Debug, Default)]
struct DeliveryFixture(std::sync::Mutex<Vec<String>>);
impl wf_watch::Delivery for DeliveryFixture {
    fn is_alive(&self, _: &wf_watch::SessionRef) -> Result<bool, wf_watch::DeliveryError> {
        Ok(true)
    }
    fn send<'a>(
        &'a self,
        _: &'a wf_watch::SessionRef,
        message: &'a str,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<(), wf_watch::DeliveryError>> + Send + 'a>,
    > {
        Box::pin(async move {
            self.0.lock().unwrap().push(message.into());
            Ok(())
        })
    }
}
#[tokio::test]
async fn hosted_completion_sends_only_notice_after_result_is_durable() {
    let root = tempfile::tempdir().unwrap();
    let mut config = RunConfig::new(root.path().into(), serde_json::Value::Null, None);
    config.notification_session = Some(wf_watch::SessionRef {
        thread_id: "thread".into(),
        host_id: "host".into(),
    });
    let dir = prepare_run(
        root.path(),
        "export const meta={name:'notice',description:'durable'}; return 'private-output';",
        &config,
    )
    .unwrap();
    let id = codex_wf::commands::run_id(&dir).unwrap();
    codex_wf::runner::write_json(
        &dir.result_path(),
        &serde_json::json!({"private":"do not send"}),
    )
    .unwrap();
    codex_wf::runner::write_json(
        &dir.path().join("notification.json"),
        &Notice::new(&id, &RunStatus::Completed).unwrap(),
    )
    .unwrap();
    let mut state = codex_wf::runner::status(&dir).unwrap();
    state.status = "completed".into();
    state.save(&dir).unwrap();
    let delivery = DeliveryFixture::default();
    codex_wf::notify::deliver(root.path(), &id, &delivery)
        .await
        .unwrap();
    let messages = delivery.0.lock().unwrap();
    assert_eq!(messages.len(), 1);
    assert!(messages[0].contains(&id) && messages[0].contains("completed"));
    assert!(!messages[0].contains("private-output") && !messages[0].contains("do not send"));
    assert!(dir.path().join("notification-delivery.json").is_file());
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
