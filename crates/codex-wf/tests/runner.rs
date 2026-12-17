#![allow(clippy::unwrap_used, clippy::expect_used)] // Test assertions only.
use codex_wf::{
    commands::{prepare_run, validate_resume},
    control::{self, ControlCommand},
    runner::{RunConfig, execute, status},
};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::{sync::Arc, time::Duration};
use wf_core::{
    AgentBackend, AgentEvent, AgentOutcome, AgentSpec, BackendFuture, RunStatus, SteerReceipt,
    SteerRequest,
    fake::{FakeBackend, FakePlan},
};
use wf_store::RunDir;

const SCRIPT: &str =
    "export const meta={name:'test',description:'runner test'}; return await agent('test');";

// Native executable startup can include OS scanning on Windows. The fixture waits
// for 60 seconds, so this still fails if the CLI inherits its captured pipes and
// waits for agent completion. Product cancellation deadlines remain unchanged.
#[cfg(feature = "test-runner")]
const NATIVE_STARTUP_TIMEOUT: Duration = Duration::from_secs(30);

#[cfg(feature = "test-runner")]
#[tokio::test]
async fn real_backend_streams_started_and_accepts_stop_before_process_finishes() {
    tokio::task::LocalSet::new().run_until(async {
        let root = tempfile::tempdir().unwrap();
        let source = "export const meta={name:'control',description:'process control'}; await agent('fast'); return await agent('panel-wait');";
        let dir = prepare_run(root.path(), source, &config(root.path())).unwrap();
        let backend = wf_codex::CodexBackend {
            program: env!("CARGO_BIN_EXE_wf-runner-test").into(),
            cwd: root.path().into(), run_dir: dir.path().into(),
        };
        let run_dir = dir.clone();
        let task = tokio::task::spawn_local(async move { execute(run_dir, Arc::new(backend)).await });
        tokio::time::timeout(NATIVE_STARTUP_TIMEOUT, async {
            loop {
                let events = wf_store::read_events(&dir).unwrap();
                if events.iter().any(|event| matches!(event, wf_core::RunEvent::AgentUpdate { id, event: wf_core::AgentEvent::Started { .. } } if id=="agent-2")) { break; }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }).await.unwrap();
        control::send(&dir, &ControlCommand::Stop).await.unwrap();
        let output = tokio::time::timeout(Duration::from_secs(2), task).await.unwrap().unwrap().unwrap();
        assert_eq!(output.status, RunStatus::Stopped);
    }).await;
}
fn config(root: &std::path::Path) -> RunConfig {
    RunConfig::new(root.to_path_buf(), serde_json::Value::Null, None)
}

#[tokio::test]
async fn control_status_does_not_rewrite_state_file() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let root = tempfile::tempdir().unwrap();
            let dir = prepare_run(root.path(), SCRIPT, &config(root.path())).unwrap();
            let plan = FakePlan {
                delay: Duration::from_secs(30),
                events: vec![],
                outcome: AgentOutcome::Stopped,
            };
            let worker = dir.clone();
            let task = tokio::task::spawn_local(async move {
                execute(worker, Arc::new(FakeBackend::new(vec![plan]))).await
            });
            tokio::time::timeout(Duration::from_secs(10), async {
                while status(&dir).unwrap().endpoint.is_none() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            let old = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
            let path = dir.state_path();
            std::fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(old)
                .unwrap();
            control::send(&dir, &ControlCommand::Status).await.unwrap();
            let final_modified = std::fs::metadata(&path).unwrap().modified().unwrap();
            control::send(&dir, &ControlCommand::Stop).await.unwrap();
            assert_eq!(task.await.unwrap().unwrap().status, RunStatus::Stopped);
            assert_eq!(final_modified, old);
        })
        .await;
}

#[tokio::test]
async fn large_result_is_durable_and_omitted_from_events() {
    let root = tempfile::tempdir().unwrap();
    let source = "export const meta={name:'large-result',description:'file result'}; return 'x'.repeat(70000);";
    let dir = prepare_run(root.path(), source, &config(root.path())).unwrap();
    let output = execute(dir.clone(), Arc::new(FakeBackend::new(vec![])))
        .await
        .unwrap();
    assert_eq!(output.status, RunStatus::Completed);
    let durable: wf_engine::RunOutput = codex_wf::runner::read_json(&dir.result_path()).unwrap();
    assert_eq!(durable, output);
    assert!(
        wf_store::read_events(&dir)
            .unwrap()
            .iter()
            .any(|event| matches!(
                event,
                wf_core::RunEvent::RunFinished {
                    status: RunStatus::Completed,
                    result: None
                }
            ))
    );
    let envelope = codex_wf::mcp::result_envelope(&dir).unwrap();
    assert_eq!(envelope["resultPath"], serde_json::json!(dir.result_path()));
    assert!(envelope["result"].is_null());
}
#[tokio::test]
async fn cli_resume_refreshes_repository_reads_when_requested() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    std::fs::write(cwd.join("input.txt"), "first").unwrap();
    let source = "export const meta={name:'repo',description:'repo fixture'}; return (await repo.read('input.txt')).content;";
    let dir = prepare_run(root.path(), source, &config(&cwd)).unwrap();
    let backend = Arc::new(FakeBackend::new(vec![]));
    let output = execute(dir.clone(), backend.clone()).await.unwrap();
    assert_eq!(output.result, "first");
    std::fs::write(cwd.join("input.txt"), "changed").unwrap();
    let output = execute(dir.clone(), backend.clone()).await.unwrap();
    assert_eq!(output.result, "first");
    let id = codex_wf::commands::run_id(&dir).unwrap();
    let child = std::process::Command::new(env!("CARGO_BIN_EXE_codex-wf"))
        .args(["resume", &id, "--force", "--invalidate-repo"])
        .env("CODEX_WF_HOME", root.path())
        .env("CODEX_HOME", root.path().join("codex-home"))
        .env("CODEX_WF_CODEX", env!("CARGO_BIN_EXE_codex-wf"))
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stderr)
    );
    let start = std::time::Instant::now();
    loop {
        if let Ok(output) = codex_wf::runner::read_json::<wf_engine::RunOutput>(&dir.result_path())
            && output.result == "changed"
        {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(30));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let entries = wf_store::read_journal(dir.journal_path()).unwrap();
    assert!(
        entries
            .iter()
            .any(|entry| matches!(entry, wf_store::JournalEntry::RepoInvalidated { .. }))
    );
    assert_eq!(backend.requests().unwrap().len(), 0);
}

#[tokio::test]
async fn cli_resume_starts_directly_without_confirmation_or_stdin() {
    let root = tempfile::tempdir().unwrap();
    let source_path = root.path().join("editable.js");
    let original = "export const meta={name:'original',description:'before'}; return 1;";
    std::fs::write(&source_path, original).unwrap();
    let mut cfg = config(root.path());
    cfg.source_path = Some(source_path.clone());
    let dir = prepare_run(root.path(), original, &cfg).unwrap();
    execute(dir.clone(), Arc::new(FakeBackend::new(vec![])))
        .await
        .unwrap();
    let meta = std::fs::read(dir.path().join("meta.json")).unwrap();
    let result = std::fs::read(dir.result_path()).unwrap();
    std::fs::write(
        &source_path,
        "export const meta={name:'edited',description:'after'}; return 2;",
    )
    .unwrap();
    let id = codex_wf::commands::run_id(&dir).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_codex-wf"))
        .args(["resume", &id, "--force"])
        .env("CODEX_WF_HOME", root.path())
        .env("CODEX_HOME", root.path().join("codex-home"))
        .env("CODEX_WF_CODEX", env!("CARGO_BIN_EXE_codex-wf"))
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!String::from_utf8_lossy(&output.stderr).contains("Start this workflow?"));
    let start = std::time::Instant::now();
    while status(&dir).unwrap().status != "completed" {
        assert!(start.elapsed() < Duration::from_secs(30));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        std::fs::read_to_string(dir.script_path())
            .unwrap()
            .contains("return 2")
    );
    assert_ne!(std::fs::read(dir.path().join("meta.json")).unwrap(), meta);
    assert_ne!(std::fs::read(dir.result_path()).unwrap(), result);
    let output: serde_json::Value = codex_wf::runner::read_json(&dir.result_path()).unwrap();
    assert_eq!(output["result"], 2);
}

#[cfg(unix)]
#[tokio::test]
async fn long_state_root_still_supports_private_control() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let root = tempfile::tempdir().unwrap();
            let state_root = root.path().join("long-state-directory-".repeat(8));
            std::fs::create_dir_all(&state_root).unwrap();
            let dir = prepare_run(&state_root, SCRIPT, &config(root.path())).unwrap();
            let plan = FakePlan {
                delay: Duration::from_secs(60),
                events: vec![],
                outcome: AgentOutcome::Stopped,
            };
            let task_dir = dir.clone();
            let task = tokio::task::spawn_local(async move {
                execute(task_dir, Arc::new(FakeBackend::new(vec![plan]))).await
            });
            let endpoint = tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    assert!(!task.is_finished(), "runner exited before control");
                    let state = status(&dir).unwrap();
                    if state.status == "running"
                        && let Some(endpoint) = state.endpoint
                    {
                        break endpoint;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("private endpoint was not published");
            assert_eq!(
                std::fs::metadata(&endpoint).unwrap().permissions().mode() & 0o777,
                0o600
            );
            let parent = std::path::Path::new(&endpoint).parent().unwrap();
            assert_eq!(
                std::fs::metadata(parent).unwrap().permissions().mode() & 0o777,
                0o700
            );
            control::send(&dir, &ControlCommand::Stop).await.unwrap();
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(2), task)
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

#[cfg(feature = "test-runner")]
#[tokio::test]
async fn captured_cli_returns_before_background_agent_finishes() {
    let root = tempfile::tempdir().unwrap();
    let script = root.path().join("workflow.js");
    std::fs::write(
        &script,
        "export const meta={name:'detach',description:'captured CLI'}; return await agent('panel-wait');",
    )
    .unwrap();
    let state_root = root.path().join("state");
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_codex-wf"));
    command
        .arg("run")
        .arg(script)
        .arg("--yes")
        .arg("--cwd")
        .arg(root.path())
        .env("CODEX_WF_HOME", &state_root)
        .env("CODEX_HOME", root.path().join("codex-home"))
        .env("CODEX_WF_CODEX", env!("CARGO_BIN_EXE_wf-runner-test"));
    let mut task = tokio::task::spawn_blocking(move || command.output().unwrap());
    let result = tokio::time::timeout(NATIVE_STARTUP_TIMEOUT, &mut task).await;
    if result.is_err() {
        // The bounded fixture eventually finishes, so a failure also reaps the CLI.
        task.await.unwrap();
        assert!(
            result.is_ok(),
            "captured run CLI waited for its background agent"
        );
        return;
    }
    let output = result.unwrap().unwrap();
    if !output.status.success() {
        for run in std::fs::read_dir(state_root.join("runs"))
            .unwrap()
            .flatten()
        {
            eprintln!(
                "runner diagnostic: {}",
                std::fs::read_to_string(run.path().join("runner.log")).unwrap_or_default()
            );
        }
    }
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let id = String::from_utf8(output.stdout).unwrap();
    let dir = RunDir::open(state_root, id.trim()).unwrap();
    assert_eq!(status(&dir).unwrap().status, "running");
    control::send(&dir, &ControlCommand::Stop).await.unwrap();
    for _ in 0..100 {
        if status(&dir).unwrap().status == "stopped" {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(status(&dir).unwrap().status, "stopped");
}

#[tokio::test]
async fn second_runner_for_same_run_fails_clearly() {
    let root = tempfile::tempdir().unwrap();
    let dir = prepare_run(root.path(), SCRIPT, &config(root.path())).unwrap();
    let _lease = wf_store::RunSink::acquire(&dir).unwrap();
    let error = execute(dir, Arc::new(FakeBackend::new(vec![])))
        .await
        .unwrap_err();
    assert!(error.contains("already has a runner"), "{error}");
}

#[tokio::test]
async fn dead_runner_is_reported_as_interrupted() {
    let root = tempfile::tempdir().unwrap();
    let dir = prepare_run(root.path(), SCRIPT, &config(root.path())).unwrap();
    let mut state = status(&dir).unwrap();
    state.status = "running".into();
    state.pid = Some(u32::MAX);
    state.save(&dir).unwrap();
    assert_eq!(status(&dir).unwrap().status, "interrupted");
}

#[tokio::test]
async fn pause_continue_stop_and_restart_work_over_control_channel() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let root = tempfile::tempdir().unwrap();
            let dir = prepare_run(root.path(), SCRIPT, &config(root.path())).unwrap();
            let plan = FakePlan {
                delay: Duration::from_secs(60),
                events: vec![],
                outcome: AgentOutcome::Stopped,
            };
            let backend = Arc::new(FakeBackend::new(vec![plan.clone(), plan]));
            let observed_backend = backend.clone();
            let task_dir = dir.clone();
            let task = tokio::task::spawn_local(async move { execute(task_dir, backend).await });
            for _ in 0..100 {
                if status(&dir).unwrap().status == "running" {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let paused = control::send(&dir, &ControlCommand::Pause).await.unwrap();
            assert_eq!(paused["paused"], true);
            let resumed = control::send(&dir, &ControlCommand::Continue)
                .await
                .unwrap();
            assert_eq!(resumed["paused"], false);
            // Runner/listener readiness precedes VM/agent startup. Observe the
            // active fake before sending an agent-specific control command.
            tokio::time::timeout(Duration::from_secs(5), async {
                while observed_backend.active() == 0 {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            })
            .await
            .unwrap();
            control::send(
                &dir,
                &ControlCommand::RestartAgent {
                    id: "agent-1".into(),
                    generation: 1,
                    model_override: None,
                    effort_override: None,
                },
            )
            .await
            .unwrap();
            control::send(&dir, &ControlCommand::Stop).await.unwrap();
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(5), task)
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

#[test]
fn resume_completed_requires_force() {
    let root = tempfile::tempdir().unwrap();
    let dir = prepare_run(root.path(), SCRIPT, &config(root.path())).unwrap();
    let mut state = status(&dir).unwrap();
    state.status = "completed".into();
    state.save(&dir).unwrap();
    assert!(
        validate_resume(&dir, false)
            .unwrap_err()
            .contains("--force")
    );
    // Still requires a journal, rather than inventing a resumable run.
    assert!(
        validate_resume(&dir, true)
            .unwrap_err()
            .contains("nothing to resume")
    );
}

#[test]
fn saved_run_paths_are_portable_and_script_is_not_executed_during_prepare() {
    let root = tempfile::Builder::new()
        .prefix("wf café ")
        .tempdir()
        .unwrap();
    let dir: RunDir = prepare_run(
        root.path(),
        "export const meta={name:'test',description:'runner test'}; throw Error('not executed');",
        &config(root.path()),
    )
    .unwrap();
    assert!(dir.script_path().exists());
    assert_eq!(status(&dir).unwrap().status, "prepared");
}

#[cfg(feature = "test-runner")]
#[tokio::test]
async fn run_returns_run_id_while_runner_continues() {
    let root = tempfile::tempdir().unwrap();
    let dir = prepare_run(root.path(), SCRIPT, &config(root.path())).unwrap();
    let started = std::time::Instant::now();
    let pid = codex_wf::commands::launch_with_program(
        &dir,
        std::path::Path::new(env!("CARGO_BIN_EXE_wf-runner-test")),
    )
    .unwrap();
    assert!(started.elapsed() < NATIVE_STARTUP_TIMEOUT);
    assert_ne!(pid, std::process::id());
    assert_eq!(status(&dir).unwrap().status, "running");
    control::send(&dir, &ControlCommand::Stop).await.unwrap();
    for _ in 0..100 {
        if status(&dir).unwrap().status == "stopped" {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(status(&dir).unwrap().status, "stopped");
}

#[tokio::test]
async fn completed_runner_resumes_without_another_backend_call() {
    let root = tempfile::tempdir().unwrap();
    let dir = prepare_run(root.path(), SCRIPT, &config(root.path())).unwrap();
    let backend = Arc::new(FakeBackend::new(vec![FakePlan {
        delay: Duration::ZERO,
        events: vec![wf_core::AgentEvent::Tokens {
            usage: wf_core::TokenUsage::from_counts(10, 2),
        }],
        outcome: AgentOutcome::Completed {
            text: "cached".into(),
            value: None,
            worktree: None,
        },
    }]));
    let first = execute(dir.clone(), backend.clone()).await.unwrap();
    assert_eq!(first.status, RunStatus::Completed);
    validate_resume(&dir, true).unwrap();
    let second = execute(dir.clone(), backend.clone()).await.unwrap();
    assert_eq!(first, second);
    assert_eq!(backend.requests().unwrap().len(), 1);
    assert!(
        wf_store::read_events(&dir)
            .unwrap()
            .iter()
            .any(|event| matches!(event, wf_core::RunEvent::AgentReused { .. }))
    );
}

#[test]
fn resume_warns_about_dirty_tree_for_write_agents() {
    let root = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(root.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "--initial-branch=main"]);
    std::fs::write(root.path().join("partial.txt"), "unfinished agent edit").unwrap();
    let source = "export const meta={name:'test',description:'write test',sandbox:'workspace-write'}; return null;";
    let dir = prepare_run(root.path(), source, &config(root.path())).unwrap();
    wf_store::Journal::open(dir.journal_path()).unwrap();
    assert!(
        codex_wf::commands::resume_warning(&dir)
            .unwrap()
            .unwrap()
            .contains("partial edits")
    );
}

#[tokio::test]
async fn stop_agent_does_not_stop_other_agents_and_restart_really_runs_again() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let root = tempfile::tempdir().unwrap();
            let dir = prepare_run(root.path(), SCRIPT, &config(root.path())).unwrap();
            let plan = FakePlan {
                delay: Duration::from_secs(60),
                events: vec![],
                outcome: AgentOutcome::Stopped,
            };
            let backend = Arc::new(FakeBackend::new(vec![plan.clone(), plan]));
            let task_backend = backend.clone();
            let task_dir = dir.clone();
            let task =
                tokio::task::spawn_local(async move { execute(task_dir, task_backend).await });
            for _ in 0..200 {
                if backend.requests().unwrap().len() == 1 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            control::send(
                &dir,
                &ControlCommand::RestartAgent {
                    id: "agent-1".into(),
                    generation: 1,
                    model_override: Some("override-fixture".into()),
                    effort_override: Some("low".into()),
                },
            )
            .await
            .unwrap();
            for _ in 0..200 {
                if backend.requests().unwrap().len() == 2 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let requests = backend.requests().unwrap();
            assert_eq!(requests.len(), 2);
            assert_eq!(requests[1].model.as_deref(), Some("override-fixture"));
            assert_eq!(requests[1].effort.as_deref(), Some("low"));
            control::send(
                &dir,
                &ControlCommand::StopAgent {
                    id: "agent-1".into(),
                    generation: 2,
                },
            )
            .await
            .unwrap();
            let output = tokio::time::timeout(Duration::from_secs(3), task)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert_eq!(output.status, RunStatus::Completed);
            assert_eq!(output.result, serde_json::Value::Null);
        })
        .await;
}

#[tokio::test]
async fn busy_script_can_be_stopped_through_control() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let root = tempfile::tempdir().unwrap();
            let dir = prepare_run(
                root.path(),
                "export const meta={name:'busy',description:'control'}; while(true) {}",
                &config(root.path()),
            )
            .unwrap();
            let run_dir = dir.clone();
            let task = tokio::task::spawn_local(async move {
                execute(run_dir, Arc::new(FakeBackend::new(vec![]))).await
            });
            let started = std::time::Instant::now();
            tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    if codex_wf::runner::read_json::<codex_wf::runner::RunnerState>(
                        &dir.state_path(),
                    )
                    .is_ok_and(|state| state.status == "running")
                    {
                        break;
                    }
                    assert!(!task.is_finished(), "workflow ended before receiving stop");
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                control::send(&dir, &ControlCommand::Stop).await.unwrap();
                let result = task.await.unwrap().unwrap();
                assert_eq!(result.status, RunStatus::Stopped);
            })
            .await
            .unwrap();
            assert!(started.elapsed() < Duration::from_secs(3));
        })
        .await;
}

#[tokio::test]
async fn prepared_execution_uses_saved_defaults_after_settings_change() {
    let root = tempfile::tempdir().unwrap();
    let global = root.path().join("config.toml");
    std::fs::write(
        &global,
        "[limits]\nmax_concurrent=2\n[defaults]\nmodel='recorded-model'\neffort='medium'",
    )
    .unwrap();
    let mut config = config(root.path());
    config.max_concurrent = Some(1);
    let dir = prepare_run(root.path(),
        "export const meta={name:'settings',description:'Persist settings'}; return await agent('fixture');",
        &config,
    ).unwrap();
    let saved = RunConfig::load(&dir).unwrap().settings.unwrap();
    assert_eq!(saved.limits.max_concurrent, 1);
    std::fs::write(&global, "[defaults]\nmodel='new-model'").unwrap();
    let backend = Arc::new(FakeBackend::new(vec![FakePlan {
        delay: Duration::ZERO,
        events: vec![],
        outcome: AgentOutcome::Completed {
            text: "ok".into(),
            value: None,
            worktree: None,
        },
    }]));
    let output = codex_wf::runner::execute(dir, backend.clone())
        .await
        .unwrap();
    assert_eq!(output.status, RunStatus::Completed);
    let request = &backend.requests().unwrap()[0];
    assert_eq!(request.model.as_deref(), Some("recorded-model"));
    assert_eq!(request.effort.as_deref(), Some("medium"));
}

#[test]
fn apply_command_exposes_the_check_only_mode() {
    let version = std::process::Command::new(env!("CARGO_BIN_EXE_codex-wf"))
        .args(["apply", "--help"])
        .output()
        .unwrap();
    assert!(
        version.status.success(),
        "{}",
        String::from_utf8_lossy(&version.stderr)
    );
    let help = String::from_utf8(version.stdout).unwrap();
    assert!(help.contains("--check"), "{help}");
}

fn fixture_repository(path: &std::path::Path) {
    let git = git2::Repository::init(path).unwrap();
    git.config()
        .unwrap()
        .set_bool("core.autocrlf", false)
        .unwrap();
    std::fs::write(path.join("tracked.txt"), "original\n").unwrap();
    let mut index = git.index().unwrap();
    index.add_path(std::path::Path::new("tracked.txt")).unwrap();
    index.write().unwrap();
    let tree = git.find_tree(index.write_tree().unwrap()).unwrap();
    let sig = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
    git.commit(Some("HEAD"), &sig, &sig, "fixture", &tree, &[])
        .unwrap();
}

fn plan(text: &str) -> FakePlan {
    FakePlan {
        delay: Duration::ZERO,
        events: vec![],
        outcome: AgentOutcome::Completed {
            text: text.into(),
            value: None,
            worktree: None,
        },
    }
}

#[tokio::test]
async fn resume_with_rerun_and_from_phase_recomputes_only_selected_scope() {
    let root = tempfile::tempdir().unwrap();
    let source = "export const meta={name:'selective',description:'fixture'}; const a=await agent('first',{phase:'a'}); const b=await agent('second',{phase:'b'}); const c=await agent('third',{phase:'c'}); return [a,b,c];";
    let dir = prepare_run(root.path(), source, &config(root.path())).unwrap();
    let initial = Arc::new(FakeBackend::new(vec![plan("a"), plan("b"), plan("c")]));
    assert_eq!(
        execute(dir.clone(), initial).await.unwrap().result,
        serde_json::json!(["a", "b", "c"])
    );
    let id = codex_wf::commands::run_id(&dir).unwrap();
    let request = |agent: &str, phase: Option<&str>| codex_wf::mcp::RunWorkflowRequest {
        resume_from: Some(id.clone()),
        force: true,
        rerun_agents: vec![agent.into()],
        from_phase: phase.map(str::to_owned),
        ..Default::default()
    };
    let mut selected = request("agent-3", None);
    selected.rerun_override = wf_core::ModelDefaults {
        model: Some("fixture-model".into()),
        effort: Some("low".into()),
    };
    let prepared = codex_wf::mcp::inspect_workflow(root.path(), selected).unwrap();
    assert!(prepared.preview.contains("at most 2 cached agents"));
    assert!(prepared.preview.contains("fixture-model"));
    prepared.launch(|_| Ok(1)).unwrap();
    let second = Arc::new(FakeBackend::new(vec![plan("C")]));
    assert_eq!(
        execute(dir.clone(), second.clone()).await.unwrap().result,
        serde_json::json!(["a", "b", "C"])
    );
    let dispatched = second.requests().unwrap();
    assert_eq!(dispatched.len(), 1);
    assert_eq!(dispatched[0].model.as_deref(), Some("fixture-model"));
    assert_eq!(dispatched[0].effort.as_deref(), Some("low"));
    let entries = wf_store::read_journal(dir.journal_path()).unwrap();
    let last = entries
        .iter()
        .rev()
        .find_map(|entry| match entry {
            wf_store::JournalEntry::AgentStarted { agent_id, .. } => Some(agent_id.as_str()),
            _ => None,
        })
        .unwrap();
    let prepared = codex_wf::mcp::inspect_workflow(root.path(), request(last, Some("b"))).unwrap();
    assert!(prepared.preview.contains("at most 1 cached agents"));
    prepared.launch(|_| Ok(1)).unwrap();
    let third = Arc::new(FakeBackend::new(vec![plan("B"), plan("D")]));
    assert_eq!(
        execute(dir, third.clone()).await.unwrap().result,
        serde_json::json!(["a", "B", "D"])
    );
    assert_eq!(third.requests().unwrap().len(), 2);
}

#[tokio::test]
async fn read_only_cache_keys_change_when_the_opted_in_git_tree_changes() {
    let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let root = fixture.path().join("state");
    let repo = fixture.path().join("repo");
    fixture_repository(&repo);
    let script = "export const meta={name:'git-cache',description:'fixture',cacheByRepoState:true}; return await agent('read');";
    let config = config(&repo);
    let dir = prepare_run(&root, script, &config).unwrap();
    let run = |text| Arc::new(FakeBackend::new(vec![plan(text)]));
    assert_eq!(
        execute(dir.clone(), run("before")).await.unwrap().result,
        "before"
    );
    let cached = run("unused");
    assert_eq!(
        execute(dir.clone(), cached.clone()).await.unwrap().result,
        "before"
    );
    assert_eq!(cached.requests().unwrap().len(), 0);
    std::fs::write(repo.join("tracked.txt"), "new contents\n").unwrap();
    let new = run("after");
    assert_eq!(execute(dir, new.clone()).await.unwrap().result, "after");
    assert_eq!(new.requests().unwrap().len(), 1);
}

#[test]
fn prepare_run_rejects_invalid_ultracode_args_before_creating_a_run_dir() {
    let root = tempfile::tempdir().unwrap();
    let source = "export const meta={name:'ultracode',description:'fixture',sandbox:'workspace-write'}; return 1;";
    let args = serde_json::json!({
        "goal":"Audit parser",
        "scope":["."],
        "constraints":[],
        "acceptance":["tests pass"],
        "mode":"review",
        "distribution":{"workers":2,"parallelism":3}
    });
    let result = prepare_run(
        root.path(),
        source,
        &RunConfig::new(root.path().into(), args, None),
    );
    assert!(result.is_err());
    assert_eq!(codex_wf::commands::list_runs(root.path()).unwrap().len(), 0);
}

#[tokio::test]
async fn ultracode_review_runner_enforces_read_only_ceiling_and_implement_keeps_write() {
    let root = tempfile::tempdir().unwrap();
    let source = "export const meta={name:'ultracode',description:'review fixture',sandbox:'workspace-write'}; return await agent('check');";
    let review_args = serde_json::json!({
        "goal":"Audit parser",
        "scope":["."],
        "constraints":[],
        "acceptance":["tests pass"],
        "mode":"review"
    });
    let dir = prepare_run(
        root.path(),
        source,
        &RunConfig::new(root.path().into(), review_args, None),
    )
    .unwrap();
    let mut saved: wf_engine::WorkflowMeta =
        codex_wf::runner::read_json(&dir.path().join("meta.json")).unwrap();
    assert_eq!(saved.sandbox, wf_core::SandboxMode::ReadOnly);
    // The runner must re-derive the ceiling from source and args, not trust meta.json.
    saved.sandbox = wf_core::SandboxMode::WorkspaceWrite;
    codex_wf::runner::write_json(&dir.path().join("meta.json"), &saved).unwrap();
    let backend = Arc::new(FakeBackend::new(vec![plan("ok")]));
    assert_eq!(
        execute(dir, backend.clone()).await.unwrap().status,
        RunStatus::Completed
    );
    let requests = backend.requests().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].sandbox, wf_core::SandboxMode::ReadOnly);

    let implement_args = serde_json::json!({
        "goal":"Implement parser fix",
        "scope":["src"],
        "constraints":[],
        "acceptance":["tests pass"],
        "mode":"implement"
    });
    let dir = prepare_run(
        root.path(),
        &source.replace(
            "agent('check')",
            "agent('check', {sandbox:'workspace-write', isolation:'worktree'})",
        ),
        &RunConfig::new(root.path().into(), implement_args, None),
    )
    .unwrap();
    let backend = Arc::new(FakeBackend::new(vec![plan("ok")]));
    execute(dir, backend.clone()).await.unwrap();
    assert_eq!(
        backend.requests().unwrap()[0].sandbox,
        wf_core::SandboxMode::WorkspaceWrite
    );
}

#[test]
fn cli_apply_check_and_apply_patches_from_preserved_worktree() {
    use wf_core::{EventSink, RunEvent};
    let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let root = fixture.path().join("state");
    let repo = fixture.path().join("repo");
    fixture_repository(&repo);
    let dir = prepare_run(&root, SCRIPT, &config(&repo)).unwrap();
    let id = codex_wf::commands::run_id(&dir).unwrap();
    let tree = wf_codex::Worktree::create_named(
        &repo,
        &dir.path().join("worktrees/tree"),
        &format!("codex-wf/{id}/agent-1"),
    )
    .unwrap();
    std::fs::write(tree.path().join("tracked.txt"), "changed\n").unwrap();
    std::fs::write(tree.path().join("added.txt"), "new file\n").unwrap();
    let tree = tree.finish().unwrap();
    {
        let sink = wf_store::RunSink::acquire(&dir).unwrap();
        let spec = wf_core::AgentSpec::new("fixture");
        sink.emit(&RunEvent::AgentStarted {
            id: "agent-1".into(),
            key: wf_core::agent_key(&spec, 0),
            spec: Box::new(spec),
            attempt: 1,
            defaults: None,
        })
        .unwrap();
        sink.emit(&RunEvent::AgentFinished {
            id: "agent-1".into(),
            outcome: AgentOutcome::Completed {
                text: "fixture".into(),
                value: None,
                worktree: Some(tree),
            },
        })
        .unwrap();
    }
    let apply = |flags: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_codex-wf"))
            .args(["apply", &id, "agent-1"])
            .args(flags)
            .env("CODEX_WF_HOME", &root)
            .env("CODEX_HOME", root.join("codex-home"))
            .output()
            .unwrap()
    };
    let checked = apply(&["--check"]);
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("tracked.txt")).unwrap(),
        "original\n"
    );
    assert!(!repo.join("added.txt").exists());
    std::fs::write(repo.join("other.txt"), "keep").unwrap();
    let dirty = apply(&[]);
    assert!(!dirty.status.success());
    assert!(String::from_utf8_lossy(&dirty.stderr).contains("destination Git worktree is dirty"));
    let applied = apply(&["--force"]);
    assert!(
        applied.status.success(),
        "{}",
        String::from_utf8_lossy(&applied.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("tracked.txt")).unwrap(),
        "changed\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("added.txt")).unwrap(),
        "new file\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("other.txt")).unwrap(),
        "keep"
    );
}

struct SteeringRunnerBackend {
    attempts: tokio::sync::watch::Sender<usize>,
    messages: std::sync::Mutex<Vec<String>>,
    wait_for_steer: bool,
    release: tokio::sync::Notify,
}

impl AgentBackend for SteeringRunnerBackend {
    fn supports_steer(&self) -> bool {
        true
    }

    fn run(
        &self,
        _spec: AgentSpec,
        _events: tokio::sync::mpsc::Sender<AgentEvent>,
        _cancel: tokio_util::sync::CancellationToken,
    ) -> BackendFuture<'_, AgentOutcome> {
        Box::pin(async {
            AgentOutcome::Completed {
                text: "direct".into(),
                value: None,
                worktree: None,
            }
        })
    }

    fn run_controlled(
        &self,
        _spec: AgentSpec,
        events: tokio::sync::mpsc::Sender<AgentEvent>,
        cancel: tokio_util::sync::CancellationToken,
        mut steering: tokio::sync::mpsc::Receiver<SteerRequest>,
    ) -> BackendFuture<'_, AgentOutcome> {
        Box::pin(async move {
            let attempt = (*self.attempts.borrow()).saturating_add(1);
            self.attempts.send_replace(attempt);
            let _ = events
                .send(AgentEvent::Started {
                    session_id: None,
                    effective_model: None,
                    effective_effort: None,
                })
                .await;
            if self.wait_for_steer {
                tokio::select! {
                    () = cancel.cancelled() => return AgentOutcome::Stopped,
                    Some(request) = steering.recv() => {
                        self.messages.lock().unwrap().push(request.message);
                        let _ = request.reply.send(SteerReceipt::Accepted);
                    }
                }
                tokio::select! {
                    () = cancel.cancelled() => return AgentOutcome::Stopped,
                    () = self.release.notified() => {}
                }
            }
            AgentOutcome::Completed {
                text: format!("attempt-{attempt}"),
                value: None,
                worktree: None,
            }
        })
    }
}

#[tokio::test]
async fn control_steering_is_generation_bound_audited_and_invalidates_resume() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let root = tempfile::tempdir().unwrap();
            let dir = prepare_run(
                root.path(),
                "export const meta={name:'steer',description:'control fixture'}; return await agent('work');",
                &config(root.path()),
            )
            .unwrap();
            let (attempts, mut attempt_rx) = tokio::sync::watch::channel(0);
            let backend = Arc::new(SteeringRunnerBackend {
                attempts,
                messages: std::sync::Mutex::new(Vec::new()),
                wait_for_steer: true,
                release: tokio::sync::Notify::new(),
            });
            let task_dir = dir.clone();
            let task_backend = backend.clone();
            let task = tokio::task::spawn_local(async move {
                execute(task_dir, task_backend).await
            });
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if *attempt_rx.borrow_and_update() >= 1 {
                        break;
                    }
                    attempt_rx.changed().await.unwrap();
                }
            })
            .await
            .unwrap();
            let status = control::send(
                &dir,
                &ControlCommand::InspectAgent {
                    id: "agent-1".into(),
                    generation: 1,
                },
            )
            .await
            .unwrap();
            assert_eq!(status["id"], "agent-1");
            assert_eq!(status["generation"], 1);
            assert_eq!(status["state"], "running");
            assert_eq!(status["canSteer"], true);
            assert!(status.get("phase").is_some());

            let secret = "private steering text";
            let steered = control::send(
                &dir,
                &ControlCommand::SteerAgent {
                    id: "agent-1".into(),
                    generation: 1,
                    message: secret.into(),
                },
            )
            .await
            .unwrap();
            assert_eq!(steered["status"], "accepted");
            assert_eq!(steered["generation"], 1);
            {let messages = backend.messages.lock().unwrap();
            assert_eq!(messages.len(), 1);
            assert_eq!(messages[0], secret);
            }
            backend.release.notify_one();
            let first = tokio::time::timeout(Duration::from_secs(5), task)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert_eq!(first.status, RunStatus::Completed);
            assert_eq!(first.result, "attempt-1");

            let events = wf_store::read_events(&dir).unwrap();
            assert!(!serde_json::to_string(&events).unwrap().contains(secret));
            let entries = wf_store::read_journal(dir.journal_path()).unwrap();
            let mut receipts = vec![];
            for entry in &entries {
                if let wf_store::JournalEntry::HostRead { read, .. } = entry
                    && let Some(audit) = wf_core::ControlAudit::from_host_read(read).unwrap()
                {
                    receipts.push(audit.receipt.clone());
                    assert_eq!(audit.action, "steer");

                    assert_eq!(audit.generation, 1);
                    assert!(audit.message_sha256.as_deref().is_some_and(|hash| hash.len() == 64));
                }
            }
            assert_eq!(receipts, ["uncertain","accepted"]);
            assert!(!serde_json::to_string(&entries).unwrap().contains(secret));

            let (second_attempts, _second_rx) = tokio::sync::watch::channel(0);
            let second = Arc::new(SteeringRunnerBackend {
                attempts: second_attempts,
                messages: std::sync::Mutex::new(Vec::new()),
                wait_for_steer: false,
                release: tokio::sync::Notify::new(),
            });
            let resumed = execute(dir, second.clone()).await.unwrap();
            assert_eq!(resumed.status, RunStatus::Completed);
            assert_eq!(resumed.result, "attempt-1");
            assert_eq!(*second.attempts.borrow(), 1);
        })
        .await;
}

#[tokio::test]
async fn typescript_workflow_runs_and_replays_repo_diff_with_fake_agents() {
    let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let root = fixture.path().join("state");
    let repo = fixture.path().join("repo");
    fixture_repository(&repo);
    std::fs::write(repo.join("tracked.txt"), "first diff\n").unwrap();
    let body = r"
export const meta = {name: 'engine-v2', description: 'native fixture',
    argsSchema: {type:'object', required:['prefix'], properties:{prefix:{type:'string'}}}} as const;
const diff: string = (await repo.gitDiff('HEAD')).content;
const reports = await parallel([1, 2, 3].map((i: number) => () => agent.try(args.prefix + i)), {concurrency: 2});
return {diff, values: reports.map(report => report.value)};
";
    let mut cfg = RunConfig::new(repo.clone(), serde_json::json!({"prefix":"new-"}), None);
    cfg.max_concurrent = Some(4);
    let dir = prepare_run(&root, body, &cfg).unwrap();
    let mut fixture_plan = plan("ok");
    fixture_plan.delay = Duration::from_millis(100);
    let first = Arc::new(FakeBackend::new(vec![fixture_plan; 3]));
    let output = execute(dir.clone(), first.clone()).await.unwrap();
    assert_eq!(output.status, RunStatus::Completed);
    assert_eq!(
        output.result["values"],
        serde_json::json!(["ok", "ok", "ok"])
    );
    assert!(
        output.result["diff"]
            .as_str()
            .unwrap()
            .contains("+first diff")
    );
    assert_eq!(first.max_active(), 2);
    std::fs::write(repo.join("tracked.txt"), "different diff\n").unwrap();
    let replay = Arc::new(FakeBackend::new(vec![]));
    assert_eq!(execute(dir, replay.clone()).await.unwrap(), output);
    assert_eq!(replay.requests().unwrap().len(), 0);
}
