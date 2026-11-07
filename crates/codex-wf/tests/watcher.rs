#![allow(clippy::unwrap_used)] // Owned watcher fixtures, fake delivery and shell assertions only.
use codex_wf::commands::watcher::{WatchPaths, prepare_monitor, run_worker, status};
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use wf_watch::{Delivery, DeliveryError, MonitorEnvironment, MonitorSpec, SessionHost, SessionRef};
#[derive(Debug, Default)]
struct Inbox(Mutex<Vec<String>>);
impl Delivery for Inbox {
    fn is_alive(&self, _: &SessionRef) -> Result<bool, DeliveryError> {
        Ok(true)
    }
    fn send<'a>(
        &'a self,
        _: &'a SessionRef,
        message: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), DeliveryError>> + Send + 'a>> {
        Box::pin(async move {
            self.0.lock().unwrap().push(message.into());
            Ok(())
        })
    }
}
#[tokio::test]
async fn approved_once_job_delivers_once_and_persists_end() {
    use codex_wf::mcp::watch::{LoopRequest, WatchService};
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let _host = SessionHost::claim(root.path(), "host", &home, &root.path().join("sock")).unwrap();
    let caller = SessionRef {
        thread_id: "thread".into(),
        host_id: "host".into(),
    };
    let mut service = WatchService::new(root.path().into());
    let prepared = service
        .loop_prepare(
            LoopRequest {
                prompt: "one reminder".into(),
                every: None,
                cron: None,
                at_unix_seconds: Some(0),
                max_wakes: 1,
            },
            caller.clone(),
            std::time::SystemTime::now(),
        )
        .unwrap();
    let id = service
        .take(
            &prepared.token,
            &prepared.preview,
            &caller,
            std::time::Instant::now(),
        )
        .unwrap()
        .launch(true, |_| Ok(0))
        .unwrap();
    let inbox = Arc::new(Inbox::default());
    run_worker(
        root.path(),
        &id,
        Arc::new(wf_core::fake::FakeBackend::new(vec![])),
        inbox.clone(),
    )
    .await
    .unwrap();
    assert_eq!(inbox.0.lock().unwrap().len(), 1);
    let paths = WatchPaths::open(root.path(), &id).unwrap();
    let job: wf_watch::Job =
        serde_json::from_slice(&std::fs::read(paths.path().join("job.json")).unwrap()).unwrap();
    assert_eq!(job.ended(), Some(wf_watch::JobEnd::OnceCompleted));
    assert_eq!(job.wakes, 1);
    assert_eq!(status(root.path(), &id).unwrap().status, "completed");
}
#[tokio::test]
async fn prepared_watcher_never_executes_until_approved_and_keeps_result() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("codex-home");
    std::fs::create_dir(&home).unwrap();
    let _host =
        SessionHost::claim(root.path(), "host", &home, &root.path().join("socket")).unwrap();
    let session = SessionRef {
        thread_id: "thread".into(),
        host_id: "host".into(),
    };
    let spec = MonitorSpec {
        id: "monitor-test".into(),
        description: "worker".into(),
        command: if cfg!(windows) {
            "Write-Output 'worker-ready'"
        } else {
            "printf 'worker-ready\\n'"
        }
        .into(),
        timeout: Duration::from_secs(10),
        session,
        cwd: root.path().into(),
        codex_home: home,
        stderr_path: root.path().join("placeholder"),
        environment: MonitorEnvironment::OutsideSandbox,
    };
    let paths = prepare_monitor(root.path(), spec).unwrap();
    let panel =
        codex_wf::commands::watch::WatchState::open(root.path(), Some("monitor-test")).unwrap();
    assert_eq!(panel.app.models.len(), 1);
    assert!(panel.app.models[0].name.contains("Monitor"));
    let inbox = Arc::new(Inbox::default());
    let backend = Arc::new(wf_core::fake::FakeBackend::new(vec![]));
    assert!(
        run_worker(root.path(), "monitor-test", backend.clone(), inbox.clone())
            .await
            .is_err()
    );
    assert!(!paths.events().exists());
    let mut state = status(root.path(), "monitor-test").unwrap();
    state.status = "approved".into();
    state.save(&paths).unwrap();
    // The in-process fixture explicitly approves this exact serialized definition.
    let hash = codex_wf::commands::digest(&std::fs::read(paths.spec()).unwrap());
    std::fs::write(
        paths.path().join("approval.json"),
        serde_json::to_vec(&hash).unwrap(),
    )
    .unwrap();
    run_worker(root.path(), "monitor-test", backend, inbox.clone())
        .await
        .unwrap();
    assert_eq!(
        status(root.path(), "monitor-test").unwrap().status,
        "completed"
    );
    assert!(paths.result().is_file());
    assert!(
        inbox
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|text| text.contains("worker-ready"))
    );
    assert!(WatchPaths::open(root.path(), "../escape").is_err());
}
