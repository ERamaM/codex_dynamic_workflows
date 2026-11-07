//! Native TUI-assisted acceptance: run the documented gate first, then verify
//! its actual owned rollout and durable watcher artifacts. Never fabricates a
//! caller, launches a second model, or accepts queue acknowledgement as a wake.
#![allow(clippy::unwrap_used, clippy::expect_used)] // Opt-in disposable native acceptance fixtures only.
use codex_wf::commands::watcher::{self, WatchDefinition, WatchPaths};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
};
struct Gate {
    root: PathBuf,
    home: PathBuf,
    rollout: PathBuf,
}
impl Gate {
    fn open() -> Self {
        assert_eq!(std::env::var("CODEX_WF_E2E").as_deref(), Ok("1"));
        let root = PathBuf::from(
            std::env::var_os("CODEX_WF_E2E_ROOT").expect("explicit disposable root required"),
        )
        .canonicalize()
        .unwrap();
        let home = PathBuf::from(
            std::env::var_os("CODEX_HOME").expect("explicit temporary home required"),
        )
        .canonicalize()
        .unwrap();
        let rollout = PathBuf::from(
            std::env::var_os("CODEX_WF_E2E_ROLLOUT")
                .expect("actual native TUI rollout path required"),
        )
        .canonicalize()
        .unwrap();
        assert!(home.starts_with(&root));
        assert!(rollout.starts_with(home.join("sessions")));
        Self {
            root,
            home,
            rollout,
        }
    }
    fn find(&self, monitor: bool) -> WatchPaths {
        let name = if monitor {
            "CODEX_WF_E2E_MONITOR_ID"
        } else {
            "CODEX_WF_E2E_LOOP_ID"
        };
        let id = std::env::var(name).expect("observed native MCP-created id required");
        let paths = WatchPaths::open(&self.root.join("state"), &id).unwrap();
        assert!(matches!(
            (monitor, paths.definition().unwrap()),
            (true, WatchDefinition::Monitor(_)) | (false, WatchDefinition::Loop(_))
        ));
        paths
    }
    fn assert_wake(&self, paths: &WatchPaths, prefix: &str, marker: &str) {
        let session = paths.definition().unwrap().session().clone();
        assert_eq!(
            wf_watch::SessionHost::endpoint(paths.root(), &session)
                .unwrap()
                .home
                .canonicalize()
                .unwrap(),
            self.home
        );
        let mut seen_thread = false;
        let mut external = 0;
        let mut final_after_event = false;
        for line in BufReader::new(std::fs::File::open(&self.rollout).unwrap()).lines() {
            let record: Value = serde_json::from_str(&line.unwrap()).unwrap();
            let payload = &record["payload"];
            if record["type"] == "session_meta" {
                assert_eq!(payload["id"], session.thread_id);
                seen_thread = true;
            }
            if record["type"] != "response_item" || payload["type"] != "message" {
                continue;
            }
            let text = payload["content"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|b| b["text"].as_str())
                .collect::<String>();
            if payload["role"] == "user" && text.starts_with(prefix) && text.contains(paths.id()) {
                external += 1;
            }
            if payload["role"] == "assistant"
                && matches!(payload["phase"].as_str(), Some("final" | "final_answer"))
                && text.trim() == marker
                && external > 0
            {
                final_after_event = true;
            }
        }
        assert!(
            seen_thread && final_after_event,
            "native public final response must follow the actual external wake"
        );
        assert_eq!(
            external, 1,
            "exactly one event wake expected; absolute gate maximum is three"
        );
    }
}
#[test]
#[ignore = "M6 native TUI acceptance consumes quota; CODEX_WF_E2E=1 and isolated gate artifacts required"]
fn e2e_monitor_event_wakes_session() {
    let gate = Gate::open();
    let paths = gate.find(true);
    let result: Value = codex_wf::runner::read_json(&paths.result()).unwrap();
    assert_eq!(
        result,
        serde_json::json!({"type":"exited","code":0,"events":1})
    );
    gate.assert_wake(
        &paths,
        "External event from codex-wf, not a user message.",
        "M6_MONITOR_WOKE",
    );
}
#[test]
#[ignore = "M6 native TUI acceptance consumes quota; one real minute and watch_stop, isolated gate artifacts required"]
fn e2e_loop_fires_once_and_stops() {
    let gate = Gate::open();
    let paths = gate.find(false);
    let job: wf_watch::Job = codex_wf::runner::read_json(&paths.path().join("job.json")).unwrap();
    assert_eq!(job.wakes, 1);
    assert_eq!(job.ended(), Some(wf_watch::JobEnd::Stopped));
    assert!(paths.stop_marker().is_file());
    assert_eq!(
        watcher::status(paths.root(), paths.id()).unwrap().status,
        "stopped"
    );
    gate.assert_wake(
        &paths,
        "Scheduled codex-wf wakeup, not a new user message.",
        "M6_LOOP_WOKE_AND_STOPPED",
    );
}
#[test]
#[ignore = "M6 native host closure gate; close its temporary frontend after close-ready.json, no model calls"]
fn e2e_host_close_stops_quiet_monitor_and_job() {
    use codex_wf::mcp::watch::{LoopRequest, MonitorRequest, WatchService};
    use std::time::{Duration, Instant, SystemTime};
    let gate = Gate::open();
    let original = gate.find(true);
    let session = original.definition().unwrap().session().clone();
    assert!(wf_watch::SessionHost::is_alive(original.root(), &session).unwrap());
    let pid_file = gate.root.join("quiet-command.pid");
    let path = pid_file.to_string_lossy();
    let command = if cfg!(windows) {
        format!(
            "[IO.File]::WriteAllText('{}',[string]$PID); Start-Sleep -Seconds 60",
            path.replace('\'', "''")
        )
    } else {
        format!(
            "printf '%s' \"$$\" > '{}'; sleep 60",
            path.replace('\'', "'\"'\"'")
        )
    };
    let mut service = WatchService::new(original.root().into());
    let monitor = service
        .monitor_prepare(
            MonitorRequest {
                command,
                description:
                    "Owned quiet closure fixture; OUTSIDE SANDBOX explicitly approved for this test"
                        .into(),
                cwd: gate.root.clone(),
                timeout_seconds: 60,
                outside_sandbox: true,
            },
            session.clone(),
        )
        .unwrap();
    let exe = PathBuf::from(
        std::env::var_os("CODEX_WF_E2E_BINARY").expect("native gate binary required"),
    );
    let start = |paths: &WatchPaths| watcher::launch_with_program(paths, &exe);
    let monitor_id = service
        .take(&monitor.token, &monitor.preview, &session, Instant::now())
        .unwrap()
        .launch(true, start)
        .unwrap();
    let job = service
        .loop_prepare(
            LoopRequest {
                prompt: "Never reached in closure test".into(),
                every: Some("1d".into()),
                cron: None,
                at_unix_seconds: None,
                max_wakes: 1,
            },
            session.clone(),
            SystemTime::now(),
        )
        .unwrap();
    let job_id = service
        .take(&job.token, &job.preview, &session, Instant::now())
        .unwrap()
        .launch(true, start)
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !pid_file.is_file() {
        assert!(Instant::now() < deadline, "quiet command did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
    let pid: u32 = std::fs::read_to_string(&pid_file).unwrap().parse().unwrap();
    codex_wf::runner::write_json(
        &gate.root.join("close-ready.json"),
        &serde_json::json!({"monitor":monitor_id,"job":job_id,"commandPid":pid}),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while wf_watch::SessionHost::is_alive(original.root(), &session).unwrap() {
        assert!(
            Instant::now() < deadline,
            "close this gate's native frontend now"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let deadline = Instant::now() + Duration::from_secs(15);
    for id in [&monitor_id, &job_id] {
        while watcher::status(original.root(), id).unwrap().status == "running" {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(
            watcher::status(original.root(), id).unwrap().status,
            "session_closed"
        );
    }
    assert_command_gone(pid);
    codex_wf::runner::write_json(&gate.root.join("close-verified.json"),&serde_json::json!({"monitor":"session_closed","job":"session_closed","ownedCommandGone":true})).unwrap();
}

fn assert_command_gone(pid: u32) {
    if cfg!(windows) {
        let status = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &format!("if (Get-Process -Id {pid} -ErrorAction SilentlyContinue) {{exit 1}}"),
            ])
            .status()
            .unwrap();
        assert!(
            status.success(),
            "owned command remains alive after closing frontend"
        );
    } else {
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
    }
}
