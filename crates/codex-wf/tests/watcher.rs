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
