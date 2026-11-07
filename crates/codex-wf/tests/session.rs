#![allow(clippy::unwrap_used)] // Temporary home/lease lifecycle assertions only.
use codex_wf::commands::session::{SessionOptions, run};
use std::{future::Future, pin::Pin, sync::Arc};
use wf_core::{AgentBackend, HostRequest};
#[derive(Debug)]
struct HostBackend;
impl AgentBackend for HostBackend {
    fn host_server(
        &self,
        request: HostRequest,
        cancel: tokio_util::sync::CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<Option<i32>, String>> + Send + '_>> {
        Box::pin(async move {
            assert!(request.home.is_dir());
            cancel.cancelled().await;
            Ok(Some(0))
        })
    }
    fn host(
        &self,
        request: HostRequest,
    ) -> Pin<Box<dyn Future<Output = Result<Option<i32>, String>> + Send + '_>> {
        Box::pin(async move {
            let session = wf_watch::SessionRef {
                thread_id: "test".into(),
                host_id: request.host_id,
            };
            assert!(wf_watch::SessionHost::is_alive(&request.root, &session).unwrap());
            assert!(request.socket.is_absolute());
            std::fs::write(
                request.root.join("seen.json"),
                serde_json::to_vec(&session).unwrap(),
            )
            .unwrap();
            Ok(Some(0))
        })
    }
    fn run(
        &self,
        spec: wf_core::AgentSpec,
        events: tokio::sync::mpsc::Sender<wf_core::AgentEvent>,
        cancel: tokio_util::sync::CancellationToken,
    ) -> Pin<Box<dyn Future<Output = wf_core::AgentOutcome> + Send + '_>> {
        Box::pin(async move {
            wf_core::fake::FakeBackend::new(vec![])
                .run(spec, events, cancel)
                .await
        })
    }
}
#[tokio::test]
async fn hosted_session_lease_covers_only_frontend_lifetime() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    std::fs::create_dir(&home).unwrap();
    run(
        root.path(),
        &home,
        SessionOptions {
            cwd: root.path().into(),
            model: None,
            prompt: None,
            sandbox: "read-only".into(),
        },
        Arc::new(HostBackend),
    )
    .await
    .unwrap();
    let session: wf_watch::SessionRef =
        serde_json::from_slice(&std::fs::read(root.path().join("seen.json")).unwrap()).unwrap();
    assert!(!wf_watch::SessionHost::is_alive(root.path(), &session).unwrap());
}
#[test]
fn hosted_protocol_requires_verified_native_version() {
    assert!(codex_wf::commands::session::require_host_version("codex-cli 0.166.0").is_err());
    assert!(codex_wf::commands::session::require_host_version("codex-cli 0.167.0").is_ok());
}
#[tokio::test]
async fn dedicated_server_stops_when_launcher_lease_is_lost() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let host =
        wf_watch::SessionHost::claim(root.path(), "host", &home, &root.path().join("socket"))
            .unwrap();
    let future =
        codex_wf::commands::session::serve_server(root.path(), "host", Arc::new(HostBackend));
    tokio::pin!(future);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(150), &mut future)
            .await
            .is_err()
    );
    drop(host);
    tokio::time::timeout(std::time::Duration::from_secs(3), future)
        .await
        .unwrap()
        .unwrap();
}
