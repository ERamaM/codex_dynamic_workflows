#![allow(clippy::unwrap_used)] // Loopback fixtures and request assertions.
use super::*;
use serde_json::json;
use std::{sync::Mutex, time::Duration};
use tokio::io::AsyncReadExt;
use wf_core::RunEvent;

use crate::commands::team_fixture::{
    MemberSpec, MessageSpec, TaskSpec, append_snapshot, build_team,
};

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
            streams: Semaphore::new(STREAM_LIMIT),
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
    let _lease = wf_store::RunLock::acquire(&dir).unwrap();
    crate::runner::RunnerState {
        status: "running".into(),
        paused: false,
        pid: Some(std::process::id()),
        endpoint: None,
        updated_at: None,
    }
    .save(&dir)
    .unwrap();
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
        while !String::from_utf8_lossy(&buffer).contains("\"status\":\"running\"") {
            let mut chunk = [0_u8; 512];
            let count = client.read(&mut chunk).await.unwrap();
            assert!(count > 0);
            buffer.extend_from_slice(&chunk[..count]);
        }
        assert!(String::from_utf8_lossy(&buffer).contains("text/event-stream"));
        assert!(String::from_utf8_lossy(&buffer).contains("observable fixture signal"));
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
    assert!(
        !seen
            .iter()
            .any(|command| matches!(command, ControlCommand::RegisterInteractive { .. }))
    );
    assert_eq!(
        seen.iter()
            .filter(|command| **command == ControlCommand::Pause)
            .count(),
        1
    );
}

#[tokio::test]
async fn web_ui_serves_large_result_json_shows_interrupted_state_and_reserves_control_slots() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "ui-result").unwrap();
    let (dashboard, _) = fixture(dir.clone()).await;
    let result = json!({"status":{"type":"completed"}, "result":"a".repeat(80 * 1024)});
    crate::runner::write_json(&dir.result_path(), &result).unwrap();
    let mut state = crate::runner::RunnerState {
        status: "completed".into(),
        paused: false,
        pid: None,
        endpoint: None,
        updated_at: None,
    };
    state.save(&dir).unwrap();
    let get = |path: &str| {
        format!(
            "GET {path} HTTP/1.1\r\nHost: {}\r\nX-Codex-Wf-Token: {}\r\n\r\n",
            dashboard.address, dashboard.token
        )
    };
    let response = request(&dashboard, get("/result")).await;
    assert!(response.starts_with("HTTP/1.1 200"), "{}", &response[..32]);
    assert_eq!(
        serde_json::from_str::<Value>(response.split_once("\r\n\r\n").unwrap().1).unwrap(),
        result
    );
    {
        let _event_slots = dashboard
            .streams
            .try_acquire_many(u32::try_from(STREAM_LIMIT).unwrap())
            .unwrap();
        assert!(
            request(&dashboard, get("/events"))
                .await
                .starts_with("HTTP/1.1 503")
        );
        let action = r#"{"command":"stop"}"#;
        let response = request(&dashboard, format!(
            "POST /control HTTP/1.1\r\nHost: {}\r\nOrigin: http://{}\r\nX-Codex-Wf-Token: {}\r\nContent-Length: {}\r\n\r\n{action}",
            dashboard.address, dashboard.address, dashboard.token, action.len()
        )).await;
        assert!(response.starts_with("HTTP/1.1 200"));
    }
    state.status = "running".into();
    state.save(&dir).unwrap();
    let (mut client, server) = tokio::io::duplex(16 * 1024);
    let stop = CancellationToken::new();
    let read = async {
        client.write_all(get("/events").as_bytes()).await.unwrap();
        let mut buffer = Vec::new();
        while !String::from_utf8_lossy(&buffer).contains("\"status\":\"interrupted\"") {
            let mut chunk = [0; 1024];
            let count = client.read(&mut chunk).await.unwrap();
            assert!(count > 0);
            buffer.extend_from_slice(&chunk[..count]);
        }
        stop.cancel();
    };
    let ((), outcome) = time::timeout(Duration::from_secs(3), async {
        tokio::join!(read, connection(server, &dashboard, stop.clone()))
    })
    .await
    .unwrap();
    outcome.unwrap();
}

#[tokio::test]
async fn web_ui_serves_authorized_shared_summary_and_accessible_controls() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "ui-summary").unwrap();
    crate::runner::RunnerState {
        status: "prepared".into(),
        paused: false,
        pid: None,
        endpoint: None,
        updated_at: None,
    }
    .save(&dir)
    .unwrap();
    let (dashboard, _) = fixture(dir).await;
    let get = |path: &str, token: bool| {
        if token {
            format!(
                "GET {path} HTTP/1.1\r\nHost: {}\r\nX-Codex-Wf-Token: {}\r\n\r\n",
                dashboard.address, dashboard.token
            )
        } else {
            format!("GET {path} HTTP/1.1\r\nHost: {}\r\n\r\n", dashboard.address)
        }
    };
    assert!(
        request(&dashboard, get("/summary", false))
            .await
            .starts_with("HTTP/1.1 401")
    );
    let response = request(&dashboard, get("/summary", true)).await;
    assert!(response.starts_with("HTTP/1.1 200"), "{}", &response[..32]);
    let body: Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(body["status"], "prepared");
    assert_eq!(body["summary"]["completed"], 0);
    assert_eq!(body["summary"]["active"], 0);
    assert!(body["summary"]["text"].as_str().unwrap().len() <= 4096);
    assert!(!body["summary"].to_string().contains('%'));
    assert!(body["cursor"].is_string());
    for needle in [
        "aria-label=\"Pause workflow\"",
        "aria-label=\"Continue workflow\"",
        "aria-label=\"Stop workflow\"",
        "aria-label=\"Show workflow detail\"",
        "Detail",
    ] {
        assert!(PAGE.contains(needle), "missing {needle}");
    }
}

#[tokio::test]
// The fixture follows one authenticated dashboard session from list through compare.
#[allow(clippy::too_many_lines)]
async fn web_ui_checkpoints_are_read_only_projected_with_cli_fallback() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "ui-checkpoints").unwrap();
    crate::runner::RunnerState {
        status: "prepared".into(),
        paused: false,
        pid: None,
        endpoint: None,
        updated_at: None,
    }
    .save(&dir)
    .unwrap();
    crate::runner::write_json(
        &dir.path().join("run.json"),
        &crate::runner::RunConfig::new(root.path().into(), json!({}), None),
    )
    .unwrap();
    std::fs::write(dir.script_path(), "return 1;").unwrap();
    let other = RunDir::create(root.path(), "ui-other").unwrap();
    crate::runner::RunnerState {
        status: "prepared".into(),
        paused: false,
        pid: None,
        endpoint: None,
        updated_at: None,
    }
    .save(&other)
    .unwrap();
    crate::runner::write_json(
        &other.path().join("run.json"),
        &crate::runner::RunConfig::new(root.path().into(), json!({}), None),
    )
    .unwrap();
    std::fs::write(other.script_path(), "return 2;").unwrap();
    let checkpoint = wf_store::checkpoint::capture(
        &dir,
        "phase",
        0,
        json!({"partial":true,"secret":"do-not-expose","content":"raw bytes"}),
        vec![],
    )
    .unwrap();
    let dashboard = fixture(dir).await;
    let get = |path: &str| {
        format!(
            "GET {path} HTTP/1.1\r\nHost: {}\r\nX-Codex-Wf-Token: {}\r\n\r\n",
            dashboard.0.address, dashboard.0.token
        )
    };
    let unauthorized = format!(
        "GET /checkpoints HTTP/1.1\r\nHost: {}\r\nX-Codex-Wf-Token: bad\r\n\r\n",
        dashboard.0.address
    );
    assert!(
        request(&dashboard.0, unauthorized)
            .await
            .starts_with("HTTP/1.1 401")
    );
    let response = request(&dashboard.0, get("/checkpoints")).await;
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    let body: Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(body["readOnly"], true);
    assert_eq!(body["fallback"]["restoreVia"], "cli");
    assert!(
        body["fallback"]["list"]
            .as_str()
            .unwrap()
            .contains("checkpoint list")
    );
    assert!(response.contains(&checkpoint), "{response}");
    assert!(!response.contains("do-not-expose"));
    assert!(!response.contains("raw bytes"));
    let response = request(
        &dashboard.0,
        get(&format!("/checkpoints/preview?id={checkpoint}")),
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    let body: Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(body["readOnly"], true);
    assert!(body["previewHash"].as_str().is_some(), "{body}");
    assert!(
        body["fallback"]["apply"]
            .as_str()
            .unwrap()
            .contains("--apply --preview-hash")
    );
    assert!(
        request(&dashboard.0, get("/checkpoints/preview"))
            .await
            .starts_with("HTTP/1.1 400")
    );
    assert!(
        request(&dashboard.0, get("/checkpoints/compare"))
            .await
            .starts_with("HTTP/1.1 400")
    );
    let response = request(
        &dashboard.0,
        get("/checkpoints/compare?otherRunId=ui-other"),
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    let body: Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(body["readOnly"], true);
    assert!(
        body["fallback"]["compare"]
            .as_str()
            .unwrap()
            .contains("compare-runs ui-checkpoints ui-other")
    );
    for forbidden in ["/checkpoints/apply", "innerHTML", "eval("] {
        assert!(!PAGE.contains(forbidden));
    }
    for needle in [
        "id=\"checkpoints\"",
        "checkpoint-list",
        "checkpoint-preview",
        "compare-runs",
        "refreshCheckpoints",
        "previewCheckpoint",
        "compareRuns",
        "Read-only",
        "CLI fallback",
        "textContent",
    ] {
        assert!(PAGE.contains(needle), "missing {needle}");
    }
}

#[tokio::test]
async fn web_ui_serves_team_board_summary_without_private_messages_and_dashboard_section() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "ui-team").unwrap();
    crate::runner::RunnerState {
        status: "running".into(),
        paused: false,
        pid: None,
        endpoint: None,
        updated_at: None,
    }
    .save(&dir)
    .unwrap();
    let secret = "private inbox message must not appear in the web summary";
    let built = build_team(
        &[
            MemberSpec::new("m1", "worker"),
            MemberSpec::new("m2", "worker"),
        ],
        &[TaskSpec::new("task-1", "m1", &["src/lib.rs"]).agent_id("agent-1")],
        &[
            MessageSpec::new("m2", "m1", secret, "secret-1"),
            MessageSpec::new("m2", "m1", "second private reminder", "secret-2"),
        ],
    )
    .unwrap();
    append_snapshot(&dir, 1, built.read).unwrap();
    let (dashboard, _) = fixture(dir).await;
    let response = request(
        &dashboard,
        format!(
            "GET /summary HTTP/1.1\r\nHost: {}\r\nX-Codex-Wf-Token: {}\r\n\r\n",
            dashboard.address, dashboard.token
        ),
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"), "{}", &response[..32]);
    let body: Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(body["team"]["tasks"][0]["id"], "task-1");
    assert_eq!(body["team"]["pending"]["m1"], 2);
    assert!(!response.contains(secret), "{response}");
    for needle in [
        "id=\"team\"",
        "aria-labelledby=\"team-title\"",
        "id=\"team-title\"",
        "Team",
        "team-tasks",
        "team-members",
        "renderTeam",
        "textContent",
        "pending",
        "dependsOn",
        "team-progress",
        "team-plan-history",
        "renderPlanHistory",
        "planHistory",
        "Revision ",
        "Reason: ",
        "added",
        "removed",
        "changed",
    ] {
        assert!(PAGE.contains(needle), "missing {needle}");
    }
}

#[tokio::test]
async fn web_ui_retries_transient_accept_errors_and_clears_state_on_resume() {
    let mut calls = 0;
    let accepted = accept_with_retry(async || {
        calls += 1;
        if calls == 1 {
            Err(io::Error::from(io::ErrorKind::Interrupted))
        } else {
            Ok(42)
        }
    })
    .await;
    assert_eq!(accepted.unwrap(), 42);
    assert_eq!(calls, 2);
    let resume = PAGE
        .split_once("case \"run_started\":")
        .unwrap()
        .1
        .split_once("break;")
        .unwrap()
        .0;
    assert!(resume.contains("clearAgents();"));
    assert!(resume.contains("clearRequests();"));
    assert!(PAGE.contains("history.replaceState"));
}

#[tokio::test]
async fn web_ui_forwards_agent_controls_with_generation_and_rejects_approval_responses() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "ui-agent-controls").unwrap();
    let (dashboard, controls) = fixture(dir).await;
    let cases = [
        (
            json!({"command":"inspect_agent","id":"agent-1","generation":2}),
            ControlCommand::InspectAgent {
                id: "agent-1".into(),
                generation: 2,
            },
        ),
        (
            json!({"command":"stop_agent","id":"agent-1","generation":2}),
            ControlCommand::StopAgent {
                id: "agent-1".into(),
                generation: 2,
            },
        ),
        (
            json!({"command":"restart_agent","id":"agent-1","generation":2,"model_override":"gpt-test","effort_override":"high"}),
            ControlCommand::RestartAgent {
                id: "agent-1".into(),
                generation: 2,
                model_override: Some("gpt-test".into()),
                effort_override: Some("high".into()),
            },
        ),
        (
            json!({"command":"steer_agent","id":"agent-1","generation":2,"message":"focus on auth"}),
            ControlCommand::SteerAgent {
                id: "agent-1".into(),
                generation: 2,
                message: "focus on auth".into(),
            },
        ),
    ];
    for (body, expected) in cases {
        let raw = body.to_string();
        let response = request(
            &dashboard,
            format!(
                "POST /control HTTP/1.1\r\nHost: {}\r\nOrigin: http://{}\r\nX-Codex-Wf-Token: {}\r\nContent-Length: {}\r\n\r\n{raw}",
                dashboard.address,
                dashboard.address,
                dashboard.token,
                raw.len()
            ),
        )
        .await;
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        let seen = controls.0.lock().unwrap();
        assert_eq!(seen.last(), Some(&expected), "{response}");
    }
    let before = controls.0.lock().unwrap().len();
    for body in [
        json!({"command":"respond_approval","client_id":"operator","request_id":"approval-1","decision":{"type":"approve_once"}}),
        json!({"command":"stop_agent","id":"agent-1"}),
    ] {
        let raw = body.to_string();
        let response = request(
            &dashboard,
            format!(
                "POST /control HTTP/1.1\r\nHost: {}\r\nOrigin: http://{}\r\nX-Codex-Wf-Token: {}\r\nContent-Length: {}\r\n\r\n{raw}",
                dashboard.address,
                dashboard.address,
                dashboard.token,
                raw.len()
            ),
        )
        .await;
        if raw.contains("respond_approval") {
            assert!(response.starts_with("HTTP/1.1 403"), "{response}");
            assert!(response.contains("interactive owner"), "{response}");
        } else {
            assert!(response.starts_with("HTTP/1.1 400"), "{response}");
            assert!(response.contains("Invalid control request"), "{response}");
        }
    }
    assert_eq!(controls.0.lock().unwrap().len(), before);
}

#[tokio::test]
async fn web_ui_derives_generation_and_has_no_script_injection_or_approval_actions() {
    for needle in [
        "inspect_agent",
        "stop_agent",
        "restart_agent",
        "steer_agent",
        "generation",
        "canSteer",
        "reason",
        "accepted",
        "unsupported",
        "uncertain",
        "rejected",
        "Controls unavailable",
        "Steer message",
    ] {
        assert!(PAGE.contains(needle), "missing {needle}");
    }
    for forbidden in [
        "respond_approval",
        "approve_once",
        "approve_for_agent",
        "innerHTML",
        "outerHTML",
        "insertAdjacentHTML",
        "document.write",
        "eval(",
        "new Function",
    ] {
        assert!(!PAGE.contains(forbidden), "forbidden {forbidden}");
    }
    let started = PAGE
        .split_once("case \"agent_started\":")
        .unwrap()
        .1
        .split_once("break;")
        .unwrap()
        .0;
    assert!(started.contains("event.attempt"));
    assert!(started.contains("generation"));
    let retry = PAGE
        .split_once("case \"retry\":")
        .unwrap()
        .1
        .split_once("break;")
        .unwrap()
        .0;
    assert!(retry.contains("event.attempt"));
    assert!(retry.contains("generation"));
}

#[tokio::test]
async fn web_ui_surfaces_explicit_control_errors() {
    struct FailingControls;
    impl Controls for FailingControls {
        fn send(&self, _command: ControlCommand) -> BackendFuture<'_, Result<Value, String>> {
            Box::pin(async { Err("agent generation is stale".into()) })
        }
    }
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "ui-error").unwrap();
    let bound = bind(0).await.unwrap();
    let dashboard = Dashboard {
        address: bound.local_addr().unwrap(),
        token: "0".repeat(64),
        dir,
        controls: Arc::new(FailingControls),
        streams: Semaphore::new(STREAM_LIMIT),
    };
    let action = r#"{"command":"steer_agent","id":"agent-1","generation":1,"message":"go"}"#;
    let response = request(
        &dashboard,
        format!(
            "POST /control HTTP/1.1\r\nHost: {}\r\nOrigin: http://{}\r\nX-Codex-Wf-Token: {}\r\nContent-Length: {}\r\n\r\n{action}",
            dashboard.address,
            dashboard.address,
            dashboard.token,
            action.len()
        ),
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 409"), "{response}");
    assert!(response.contains("agent generation is stale"), "{response}");
}
