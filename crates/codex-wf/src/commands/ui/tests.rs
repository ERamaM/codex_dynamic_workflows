#![allow(clippy::unwrap_used)] // Loopback fixtures and request assertions.
use super::*;
use serde_json::json;
use std::{sync::Mutex, time::Duration};
use tokio::io::AsyncReadExt;
use wf_core::RunEvent;

#[derive(Default)]
struct FixtureControls(Mutex<Vec<ControlCommand>>);
impl Controls for FixtureControls {
    fn send(&self, command: ControlCommand) -> BackendFuture<'_, Result<Value, String>> {
        Box::pin(async move {
            self.0.lock().unwrap().push(command);
            Ok(json!({"status":"running"}))
        })
    }
}

async fn fixture(dir: RunDir) -> (Dashboard, Arc<FixtureControls>) {
    let bound = bind(0).await.unwrap();
    let address = bound.local_addr().unwrap();
    assert!(address.ip().is_loopback());
    assert_ne!(address.port(), 0);
    let controls = Arc::new(FixtureControls::default());
    (
        Dashboard {
            address,
            token: "0".repeat(64),
            dir,
            controls: controls.clone(),
        },
        controls,
    )
}

async fn request(dashboard: &Dashboard, message: String) -> String {
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    let driver = connection(server, dashboard, CancellationToken::new());
    let client = async move {
        client.write_all(message.as_bytes()).await.unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).await.unwrap();
        response
    };
    let (response, outcome) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(client, driver)
    })
    .await
    .unwrap();
    outcome.unwrap();
    response
}

#[tokio::test]
async fn web_ui_binds_loopback_only_and_rejects_missing_or_wrong_token() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "ui-auth").unwrap();
    let (dashboard, _) = fixture(dir).await;
    for (url, status) in [
        ("/".into(), "401"),
        (format!("/?token={}", "1".repeat(64)), "401"),
        (format!("/?token={}", dashboard.token), "200"),
    ] {
        let reply = request(
            &dashboard,
            format!("GET {url} HTTP/1.1\r\nHost: {}\r\n\r\n", dashboard.address),
        )
        .await;
        assert!(reply.starts_with(&format!("HTTP/1.1 {status}")), "{reply}");
    }
    let reply = request(
        &dashboard,
        format!(
            "GET /?token={} HTTP/1.1\r\nHost: attacker.invalid\r\n\r\n",
            dashboard.token
        ),
    )
    .await;
    assert!(reply.starts_with("HTTP/1.1 403"));
    let reply = request(
        &dashboard,
        format!(
            "GET /?token={} HTTP/1.1\r\nHost: {}\r\nHost: {}\r\n\r\n",
            dashboard.token, dashboard.address, dashboard.address
        ),
    )
    .await;
    assert!(reply.starts_with("HTTP/1.1 400"));
}

#[tokio::test]
async fn web_ui_streams_run_events_over_sse_and_proxies_control_commands() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "ui-sse").unwrap();
    wf_store::append_event(
        &dir,
        &RunEvent::Log {
            message: "observable fixture signal".into(),
        },
    )
    .unwrap();
    let (dashboard, controls) = fixture(dir).await;
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    let stop = CancellationToken::new();
    let driver = connection(server, &dashboard, stop.clone());
    let read = async {
        client
            .write_all(
                format!(
                    "GET /events?token={} HTTP/1.1\r\nHost: {}\r\n\r\n",
                    dashboard.token, dashboard.address
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut buffer = vec![];
        while !String::from_utf8_lossy(&buffer).contains("observable fixture signal") {
            let mut chunk = [0_u8; 512];
            let count = client.read(&mut chunk).await.unwrap();
            assert!(count > 0);
            buffer.extend_from_slice(&chunk[..count]);
        }
        assert!(String::from_utf8_lossy(&buffer).contains("text/event-stream"));
        let action = r#"{"command":"pause"}"#;
        let query_token = request(
            &dashboard,
            format!(
                "POST /control?token={} HTTP/1.1\r\nHost: {}\r\nOrigin: http://{}\r\nContent-Length: {}\r\n\r\n{action}",
                dashboard.token, dashboard.address, dashboard.address, action.len()
            ),
        )
        .await;
        assert!(query_token.starts_with("HTTP/1.1 405"));
        for (origin, expected) in [
            ("http://not-local.invalid".into(), "403"),
            (format!("http://{}", dashboard.address), "200"),
        ] {
            let response = request(&dashboard,format!(
                "POST /control HTTP/1.1\r\nHost: {}\r\nOrigin: {origin}\r\nX-Codex-Wf-Token: {}\r\nContent-Length: {}\r\n\r\n{action}",
                dashboard.address,dashboard.token,action.len()
            )).await;
            assert!(
                response.starts_with(&format!("HTTP/1.1 {expected}")),
                "{response}"
            );
        }
        stop.cancel();
    };
    let ((), outcome) =
        tokio::time::timeout(Duration::from_secs(4), async { tokio::join!(read, driver) })
            .await
            .unwrap();
    outcome.unwrap();
    let seen = controls.0.lock().unwrap();
    assert!(seen.iter().any(|command| matches!(
        command,
        ControlCommand::RegisterInteractive { ttl_secs: 15, .. }
    )));
    assert_eq!(
        seen.iter()
            .filter(|command| **command == ControlCommand::Pause)
            .count(),
        1
    );
    assert!(seen.iter().any(|command| matches!(
        command,
        ControlCommand::RegisterInteractive { ttl_secs: 0, .. }
    )));
}
