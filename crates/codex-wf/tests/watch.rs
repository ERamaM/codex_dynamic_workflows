#![allow(clippy::unwrap_used)] // Test assertions and owned temporary data only.
use clap::Parser;
use codex_wf::{
    commands::{prepare_run, run_id, watch::WatchState},
    runner::RunConfig,
};
use std::{sync::Arc, time::Duration};
use wf_core::{
    AgentOutcome, ControlCommand, RunEvent, RunStatus,
    fake::{FakeBackend, FakePlan},
};
use wf_tui::{
    View,
    terminal::{KeyCode, KeyEvent, KeyModifiers},
};
const SCRIPT: &str = "export const meta={name:'watch',description:'panel test',phases:[{title:'Review'}]}; return await agent('wait');";
fn prepare(root: &std::path::Path) -> wf_store::RunDir {
    prepare_run(
        root,
        SCRIPT,
        &RunConfig::new(root.into(), serde_json::Value::Null, None),
    )
    .unwrap()
}
fn key(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)
}

#[test]
fn watch_isolates_corrupt_run_event_log_without_crashing_multi_run_panel() {
    let root = tempfile::tempdir().unwrap();
    let good = prepare(root.path());
    let bad = prepare(root.path());
    let good_id = run_id(&good).unwrap();
    let bad_id = run_id(&bad).unwrap();
    std::fs::write(bad.events_path(), "not json\n").unwrap();
    wf_store::append_event(
        &good,
        &RunEvent::Log {
            message: "available".into(),
        },
    )
    .unwrap();
    let watch = WatchState::open(root.path(), None).unwrap();
    let good = watch
        .app
        .models
        .iter()
        .find(|model| model.run_id == good_id)
        .unwrap();
    let bad = watch
        .app
        .models
        .iter()
        .find(|model| model.run_id == bad_id)
        .unwrap();
    assert_eq!(good.logs, ["available"]);
    assert!(
        matches!(&bad.terminal, Some(RunStatus::Failed {message}) if message.contains("Event log"))
    );
}

#[test]
fn cli_accepts_watch_with_optional_run_id() {
    let cli = codex_wf::cli::Cli::try_parse_from(["codex-wf", "watch", "run-test"]).unwrap();
    assert!(
        matches!(cli.command,codex_wf::cli::Command::Watch {run_id:Some(id), ..} if id=="run-test")
    );
    assert!(codex_wf::cli::Cli::try_parse_from(["codex-wf", "watch"]).is_ok());
}
#[test]
fn watcher_waits_for_events_and_reopens_without_state_loss() {
    use std::io::Write;
    let root = tempfile::tempdir().unwrap();
    let dir = prepare(root.path());
    let id = run_id(&dir).unwrap();
    let mut watch = WatchState::open(root.path(), Some(&id)).unwrap();
    assert_eq!(watch.app.models[0].name, "watch");
    assert!(!watch.app.models[0].started);
    wf_store::append_event(
        &dir,
        &RunEvent::RunStarted {
            run_id: id.clone(),
            name: "watch".into(),
            phases: vec!["Review".into()],
        },
    )
    .unwrap();
    let mut bytes = serde_json::to_vec(&RunEvent::Log {
        message: "cafÃ© partial".into(),
    })
    .unwrap();
    bytes.push(b'\n');
    let split = bytes.len() - 3;
    std::fs::OpenOptions::new()
        .append(true)
        .open(dir.events_path())
        .unwrap()
        .write_all(&bytes[..split])
        .unwrap();
    watch.poll().unwrap();
    assert_eq!(watch.app.models[0].logs, Vec::<String>::new());
    std::fs::OpenOptions::new()
        .append(true)
        .open(dir.events_path())
        .unwrap()
        .write_all(&bytes[split..])
        .unwrap();
    watch.poll().unwrap();
    assert_eq!(watch.app.models[0].logs, vec!["cafÃ© partial"]);
    let reopened = WatchState::open(root.path(), Some(&id)).unwrap();
    assert_eq!(watch.app.models, reopened.app.models);
}
#[test]
fn watcher_discovers_new_runs_after_starting_with_no_state_root() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("new-state");
    let mut watch = WatchState::open(&state, None).unwrap();
    assert_eq!(watch.app.models.len(), 0);
    std::fs::create_dir_all(&state).unwrap();
    prepare(&state);
    prepare(&state);
    watch.poll().unwrap();
    assert_eq!(watch.app.models.len(), 2);
    assert_eq!(watch.app.view, View::Runs);
}
#[test]
fn watcher_rejects_event_log_belonging_to_a_different_run() {
    let root = tempfile::tempdir().unwrap();
    let dir = prepare(root.path());
    let id = run_id(&dir).unwrap();
    wf_store::append_event(
        &dir,
        &RunEvent::RunStarted {
            run_id: "other-run".into(),
            name: "wrong".into(),
            phases: vec![],
        },
    )
    .unwrap();
    assert!(
        WatchState::open(root.path(), Some(&id))
            .unwrap_err()
            .contains("run id")
    );
}
#[tokio::test]
async fn closing_and_reopening_panel_preserves_paused_runner_and_controls_it() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let root = tempfile::tempdir().unwrap();
            let dir = prepare(root.path());
            let id = run_id(&dir).unwrap();
            let plan = FakePlan {
                delay: Duration::from_secs(60),
                events: vec![],
                outcome: AgentOutcome::Stopped,
            };
            let runner_dir = dir.clone();
            let task = tokio::task::spawn_local(async move {
                codex_wf::runner::execute(runner_dir, Arc::new(FakeBackend::new(vec![plan]))).await
            });
            let mut watch = WatchState::open(root.path(), Some(&id)).unwrap();
            for _ in 0..100 {
                watch.poll().unwrap();
                if !watch.app.read_only() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let pause = watch.app.handle_key(key('p')).unwrap();
            assert_eq!(pause, ControlCommand::Pause);
            watch.send(&pause).await.unwrap();
            watch.poll().unwrap();
            assert!(watch.app.models[0].paused);
            assert_eq!(watch.app.handle_key(key('q')), None);
            drop(watch);
            assert!(!task.is_finished());
            let mut reopened = WatchState::open(root.path(), Some(&id)).unwrap();
            assert!(reopened.app.models[0].paused);
            assert!(!reopened.app.read_only());
            assert_eq!(reopened.app.handle_key(key('x')), None);
            let stop = reopened.app.handle_key(key('y')).unwrap();
            reopened.send(&stop).await.unwrap();
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(3), task)
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap()
                    .status,
                RunStatus::Stopped
            );
        })
        .await;
}

#[tokio::test]
async fn panel_stops_one_agent_and_restarts_another_without_stopping_the_run() {
    tokio::task::LocalSet::new().run_until(async {
        let root = tempfile::tempdir().unwrap();
        let script = "export const meta={name:'parallel',description:'controls',phases:[{title:'Review'}]}; phase('Review'); return await parallel([()=>agent('first'),()=>agent('second')]);";
        let dir = prepare_run(root.path(), script, &RunConfig::new(root.path().into(), serde_json::Value::Null, None)).unwrap();
        let id = run_id(&dir).unwrap();
        let plan = FakePlan { delay: Duration::from_secs(60), events: vec![], outcome: AgentOutcome::Stopped };
        let backend = Arc::new(FakeBackend::new(vec![plan.clone(), plan.clone(), plan]));
        let runner_backend = backend.clone();
        let task = tokio::task::spawn_local(async move { codex_wf::runner::execute(dir, runner_backend).await });
        let mut watch = WatchState::open(root.path(), Some(&id)).unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while backend.active() != 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        watch.poll().unwrap();
        watch.app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(watch.app.view, View::Agents { .. }));
        let stop = watch.app.handle_key(key('x')).unwrap();
        assert_eq!(
            stop,
            ControlCommand::StopAgent {
                id: "agent-1".into(),
                generation: 1,
            }
        );
        watch.send(&stop).await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                watch.poll().unwrap();
                if watch.app.models[0].agents["agent-1"].outcome == Some(AgentOutcome::Stopped) { break; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        assert_eq!(backend.active(), 1);
        assert!(!task.is_finished());
        assert_eq!(watch.app.models[0].agents["agent-2"].state, wf_tui::AgentState::Running);
        watch.app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        let restart = watch.app.handle_key(key('r')).unwrap();
        assert_eq!(
            restart,
            ControlCommand::RestartAgent {
                id: "agent-2".into(),
                generation: 1,
                model_override: None,
                effort_override: None,
            }
        );
        watch.send(&restart).await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while backend.requests().unwrap().len() != 3 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        assert_eq!(backend.active(), 1);
        assert!(!task.is_finished());
        watch.app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        watch.app.handle_key(key('x'));
        let stop = watch.app.handle_key(key('y')).unwrap();
        watch.send(&stop).await.unwrap();
        assert_eq!(tokio::time::timeout(Duration::from_secs(3), task).await.unwrap().unwrap().unwrap().status, RunStatus::Stopped);
    }).await;
}
#[test]
fn captured_watch_refuses_noninteractive_terminal_without_raw_mode() {
    let root = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_codex-wf"))
        .arg("watch")
        .env("CODEX_WF_HOME", root.path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("interactive terminal"));
}

#[test]
fn watcher_preserves_final_failure_while_runner_is_still_shutting_down() {
    let root = tempfile::tempdir().unwrap();
    let dir = prepare(root.path());
    let id = run_id(&dir).unwrap();
    let _lease = wf_store::RunLock::acquire(&dir).unwrap();
    let mut state = codex_wf::runner::status(&dir).unwrap();
    state.status = "running".into();
    state.save(&dir).unwrap();
    wf_store::append_event(
        &dir,
        &RunEvent::RunStarted {
            run_id: id.clone(),
            name: "watch".into(),
            phases: vec![],
        },
    )
    .unwrap();
    let failure = RunStatus::Failed {
        message: "specific workflow error".into(),
    };
    wf_store::append_event(
        &dir,
        &RunEvent::RunFinished {
            status: failure.clone(),
            result: None,
        },
    )
    .unwrap();
    let watch = WatchState::open(root.path(), Some(&id)).unwrap();
    assert_eq!(watch.app.models[0].terminal, Some(failure));
    assert!(watch.app.read_only());
}

#[test]
fn finished_elapsed_does_not_keep_growing() {
    let root = tempfile::tempdir().unwrap();
    let dir = prepare(root.path());
    let id = run_id(&dir).unwrap();
    wf_store::append_event(
        &dir,
        &RunEvent::RunFinished {
            status: RunStatus::Completed,
            result: None,
        },
    )
    .unwrap();
    let watch = WatchState::open(root.path(), Some(&id)).unwrap();
    let first = watch.elapsed();
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(watch.elapsed(), first);
}

#[test]
fn watch_survives_external_clean_without_exiting() {
    let root = tempfile::tempdir().unwrap();
    let dir = prepare(root.path());
    let id = run_id(&dir).unwrap();
    let mut watch = WatchState::open(root.path(), Some(&id)).unwrap();
    codex_wf::commands::clean_runs(
        root.path(),
        &codex_wf::commands::CleanOptions {
            older_than: Duration::ZERO,
            apply: true,
            now: std::time::SystemTime::now(),
        },
    )
    .unwrap();
    assert!(!dir.path().exists());
    watch.poll().unwrap();
    assert!(watch.app.notice.as_deref().unwrap().contains("was removed"));
    assert!(watch.app.read_only());
}
