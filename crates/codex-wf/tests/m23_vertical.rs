//! M23-T1 integrated offline vertical acceptance.
//!
//! Limitations: this test uses the public MCP server surface with a
//! deterministic fake `AgentBackend`; it never starts Codex, accesses the
//! network or uses real credentials. Git SHA-1 and SHA-256 repositories are
//! created through the Git CLI with synthetic identities, and SHA-256 is
//! never skipped. Quota is simulated with a synthetic provider reset
//! timestamp and a real durable alarm. The interruption runs in a
//! self-spawned test-binary subprocess killed after quota persistence. This
//! does not prove native Codex behavior, hosted-session automatic delivery,
//! or OS-level power-loss durability beyond process termination.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
// Offline M23-T1 fixture setup, subprocess harness and test assertions only.
#![allow(clippy::needless_pass_by_value)]
// MCP fixture helpers own synthetic JSON request payloads only.

#[path = "m23_vertical/backend.rs"]
mod backend;
#[path = "m23_vertical/fixture.rs"]
mod fixture;
#[path = "m23_vertical/harness.rs"]
mod harness;

use fixture::{GitFormat, RepoCase};
use harness::{ChildGuard, Client};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use wf_core::{ControlAudit, RunEvent};
use wf_store::{JournalEntry, RunDir};

const CORRECTION: &str = "m23-corrected";
const VERTICAL_SCRIPT: &str = include_str!("m23_vertical/vertical.js");

#[derive(Debug)]
struct Evidence {
    result: Value,
    worktree_rel: PathBuf,
    worktree_file: String,
    worktree_diff: String,
    repo_file: String,
    branch_suffix: String,
}

#[test]
fn m23_vertical_child_runner() {
    if std::env::var_os("M23_CHILD_RUN_DIR").is_none() {
        return;
    }
    if let Err(error) = backend::child_entry() {
        panic!("M23 child runner failed: {error}");
    }
}

#[test]
fn m23_git_fixture_uses_sha1_and_sha256_with_synthetic_identity() {
    for format in [GitFormat::Sha1, GitFormat::Sha256] {
        let case = fixture::create(format);
        assert_eq!(case.object_format, format.name());
        assert_eq!(case.head.len(), format.hash_len());
        assert_eq!(case.identity, "M23 Fixture <m23@example.invalid>");
    }
}

#[tokio::test]
async fn m23_vertical_control_and_interruption_recovery_match() {
    for format in [GitFormat::Sha1, GitFormat::Sha256] {
        let fixture_name = format!("m23-{}", format.name());
        let control_case = fixture::create(format);
        let control = run_control(&control_case, &fixture_name).await;
        let recovery_case = fixture::create(format);
        let recovered = run_recovered(&recovery_case, &fixture_name).await;
        assert_eq!(
            control.result,
            recovered.result,
            "{} result differs from uninterrupted control",
            format.name()
        );
        assert_eq!(control.worktree_rel, recovered.worktree_rel);
        assert_eq!(control.worktree_file, recovered.worktree_file);
        assert_eq!(control.worktree_diff, recovered.worktree_diff);
        assert_eq!(control.repo_file, recovered.repo_file);
        assert_eq!(control.branch_suffix, recovered.branch_suffix);
    }
}

async fn run_control(case: &RepoCase, fixture_name: &str) -> Evidence {
    let mut client = Client::connect(&case.state, harness::launch_control).await;
    let run_id = start_workflow(&mut client, case, fixture_name).await;
    let dir = select_run(&case.state, &run_id);
    let _guard = ChildGuard::new(&dir);
    let patch_agent = wait_for_agent(&dir, "Patch").await;
    send_correction(&mut client, &run_id, &patch_agent, CORRECTION).await;
    let finished = wait_terminal(&mut client, &run_id).await;
    assert_single_final_delivery(&mut client, &dir, &run_id).await;
    let evidence = verify_run(case, &dir, &finished, fixture_name);
    harness::reap(&dir).expect("control child runner exit");
    evidence
}

async fn run_recovered(case: &RepoCase, fixture_name: &str) -> Evidence {
    let mut client = Client::connect(&case.state, harness::launch_interrupt).await;
    let run_id = start_workflow(&mut client, case, fixture_name).await;
    let dir = select_run(&case.state, &run_id);
    let _guard = ChildGuard::new(&dir);
    let patch_agent = wait_for_agent(&dir, "Patch").await;
    send_correction(&mut client, &run_id, &patch_agent, CORRECTION).await;
    wait_for_quota(&dir).await;
    assert_eq!(run_finished_count(&dir), 0, "terminal delivery before kill");
    harness::kill(&dir).expect("kill runner after quota persistence");
    assert_eq!(
        codex_wf::runner::status(&dir)
            .expect("recovered status")
            .status,
        "interrupted"
    );
    let resumed = client
        .call_tool_ok(
            "workflow_run",
            json!({"resume_from": run_id.as_str(), "force": true}),
        )
        .await;
    assert_eq!(resumed["runId"], json!(run_id.as_str()));
    let finished = wait_terminal(&mut client, &run_id).await;
    assert_single_final_delivery(&mut client, &dir, &run_id).await;
    let evidence = verify_run(case, &dir, &finished, fixture_name);
    harness::reap(&dir).expect("recovered child runner exit");
    evidence
}

async fn start_workflow(client: &mut Client, case: &RepoCase, fixture_name: &str) -> String {
    let started = client
        .call_tool_ok(
            "workflow_run",
            json!({
                "script": VERTICAL_SCRIPT,
                "cwd": case.repo.as_path(),
                "args": {"fixture": fixture_name},
                "wait_seconds": 0,
            }),
        )
        .await;
    started["runId"]
        .as_str()
        .expect("workflow_run runId")
        .to_owned()
}

fn select_run(state: &Path, run_id: &str) -> RunDir {
    codex_wf::commands::select_run(state, Some(run_id)).expect("M23 run directory")
}

async fn wait_for_agent(dir: &RunDir, label: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(events) = wf_store::read_events(dir) {
            for event in events {
                if let RunEvent::AgentStarted { id, spec, .. } = event
                    && spec.label.as_deref() == Some(label)
                {
                    return id;
                }
            }
        }
        assert!(Instant::now() < deadline, "agent {label} did not start");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn send_correction(client: &mut Client, run_id: &str, agent_id: &str, message: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let inspect = client
            .call_tool(
                "workflow_control",
                json!({
                    "runId": run_id,
                    "action": "inspect_agent",
                    "agent_id": agent_id,
                    "generation": 1,
                }),
            )
            .await;
        if let Ok(value) = inspect
            && value["status"]["canSteer"].as_bool() == Some(true)
        {
            let steered = client
                .call_tool(
                    "workflow_control",
                    json!({
                        "runId": run_id,
                        "action": "steer_agent",
                        "agent_id": agent_id,
                        "generation": 1,
                        "message": message,
                    }),
                )
                .await;
            if let Ok(value) = steered
                && value["status"]["status"].as_str() == Some("accepted")
            {
                return;
            }
        }
        assert!(
            Instant::now() < deadline,
            "correction was not accepted for {agent_id}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_for_quota(dir: &RunDir) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let alarm = dir.path().join("quota-alarm.json").is_file();
        let armed = wf_store::read_events(dir).is_ok_and(|events| {
            events.iter().any(|event| {
                matches!(
                    event,
                    RunEvent::Limit { message } if message.contains("quota wake armed")
                )
            })
        });
        if alarm && armed {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "quota pause and durable alarm were not persisted"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_terminal(client: &mut Client, run_id: &str) -> Value {
    let finished = client
        .call_tool_ok(
            "workflow_wait",
            json!({"runId": run_id, "timeout_seconds": 30}),
        )
        .await;
    assert_eq!(finished["status"], "completed", "{finished}");
    assert_eq!(finished["wait"]["terminal"], true, "{finished}");
    finished
}

async fn assert_single_final_delivery(client: &mut Client, dir: &RunDir, run_id: &str) {
    let wait = json!({"runId": run_id, "timeout_seconds": 1});
    let (first, first_notifications) = client
        .tool_with_progress("workflow_wait", wait.clone(), "m23-final")
        .await;
    assert_eq!(first["status"], "completed", "{first}");
    assert_eq!(first["wait"]["terminal"], true, "{first}");
    assert_eq!(first_notifications.len(), 1, "one final delivery");
    let (_, repeated) = client
        .tool_with_progress("workflow_wait", wait, "m23-final")
        .await;
    assert!(repeated.is_empty(), "final delivery must not repeat");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(notice) =
            codex_wf::runner::read_json::<Value>(&dir.path().join("notification.json"))
        {
            assert_eq!(notice["runId"], json!(run_id));
            assert_eq!(notice["status"], "completed");
            return;
        }
        assert!(Instant::now() < deadline, "notification was not written");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn verify_run(case: &RepoCase, dir: &RunDir, finished: &Value, fixture_name: &str) -> Evidence {
    assert_eq!(finished["status"], "completed", "{finished}");
    let evidence = collect_evidence(case, dir, finished);
    assert_result(&finished["result"], fixture_name);
    assert_events_and_journal(dir);
    assert_eq!(evidence.repo_file, "value = \"original\"\n");
    assert_eq!(
        evidence.worktree_file,
        format!("value = \"{CORRECTION}\"\n")
    );
    assert!(
        evidence
            .worktree_diff
            .contains(&format!("+value = \"{CORRECTION}\"")),
        "{}",
        evidence.worktree_diff
    );
    assert_eq!(evidence.branch_suffix, "agent-1");
    assert_eq!(
        evidence.worktree_rel,
        PathBuf::from("worktrees").join("tree-agent-1")
    );
    evidence
}

fn collect_evidence(case: &RepoCase, dir: &RunDir, finished: &Value) -> Evidence {
    let result = finished["result"].clone();
    let worktree = wf_store::read_events(dir)
        .expect("read events")
        .into_iter()
        .find_map(|event| match event {
            RunEvent::AgentFinished {
                outcome:
                    wf_core::AgentOutcome::Completed {
                        worktree: Some(tree),
                        ..
                    },
                ..
            } => Some(tree),
            _ => None,
        })
        .expect("retained worktree event");
    assert!(worktree.changed, "isolated worktree must retain changes");
    let path = worktree.path;
    let relative = path
        .strip_prefix(dir.path())
        .expect("worktree stays under run directory")
        .to_path_buf();
    let worktree_file = std::fs::read_to_string(path.join("src").join("value.txt"))
        .expect("read worktree value file");
    let repo_file = std::fs::read_to_string(case.repo.join("src").join("value.txt"))
        .expect("read repository value file");
    let branch_suffix = worktree
        .branch
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_owned();
    let worktree_diff = result["patch"]["content"]
        .as_str()
        .expect("patch content")
        .to_owned();
    Evidence {
        result,
        worktree_rel: relative,
        worktree_file,
        worktree_diff,
        repo_file,
        branch_suffix,
    }
}

fn assert_result(result: &Value, fixture_name: &str) {
    assert_eq!(result["fixture"], fixture_name);
    let patch = &result["patch"];
    assert_eq!(patch["files"], json!(["src/value.txt"]));
    assert_eq!(patch["empty"], false);
    assert_eq!(patch["truncated"], false);
    assert!(
        patch["content"]
            .as_str()
            .is_some_and(|text| text.contains(&format!("+value = \"{CORRECTION}\"")))
    );
    let tasks = result["tasks"].as_array().expect("tasks array");
    assert_eq!(tasks.len(), 2);
    let patch_task = tasks
        .iter()
        .find(|task| task["id"] == "patch")
        .expect("patch task");
    assert_eq!(patch_task["state"], "done");
    assert_eq!(patch_task["owner"], "worker-1");
    assert_eq!(patch_task["write"], true);
    assert_eq!(patch_task["orphan"], false);
    assert_eq!(patch_task["reason"], "independent verification passed");
    assert_eq!(patch_task["result"]["patch"], result["patch"]);
    let audit_task = tasks
        .iter()
        .find(|task| task["id"] == "audit")
        .expect("audit task");
    assert_eq!(audit_task["state"], "done");
    assert_eq!(audit_task["owner"], "worker-2");
    assert_eq!(audit_task["write"], false);
    assert_eq!(audit_task["orphan"], false);
    assert_eq!(audit_task["reason"], "independent verification passed");
    let audit: Value = serde_json::from_str(
        audit_task["result"]
            .as_str()
            .expect("audit structured result"),
    )
    .expect("audit JSON");
    assert_eq!(audit["inspected"], json!(["src/value.txt"]));
    assert_eq!(audit["testsPassed"], true);
    let history = result["planHistory"].as_array().expect("planHistory");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["revision"], 1);
    assert_eq!(
        history[0]["inputHash"].as_str().expect("inputHash").len(),
        64
    );
}

fn assert_events_and_journal(dir: &RunDir) {
    let events = wf_store::read_events(dir).expect("read events");
    assert_eq!(run_finished_count(dir), 1, "one terminal delivery");
    assert!(
        events.iter().any(|event| {
            matches!(event, RunEvent::Limit { message } if message.contains("quota"))
        }),
        "quota simulation must be durably visible"
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, RunEvent::Paused { paused: true }))
    );
    assert!(events.iter().any(|event| {
        matches!(
            event,
            RunEvent::AgentStarted { spec, .. }
                if spec.label.as_deref() == Some("Patch") && spec.isolation.is_some()
        )
    }));
    let entries = wf_store::read_journal(dir.journal_path()).expect("read journal");
    assert!(
        entries
            .iter()
            .any(|entry| { matches!(entry, JournalEntry::AgentStarted { isolated: true, .. }) })
    );
    let expected = codex_wf::commands::digest(CORRECTION.as_bytes());
    let mut accepted = 0;
    for entry in &entries {
        if let JournalEntry::HostRead { read, .. } = entry
            && let Some(audit) = ControlAudit::from_host_read(read).expect("audit record")
            && audit.action == "steer"
            && audit.receipt == "accepted"
        {
            assert_eq!(audit.generation, 1);
            assert_eq!(audit.message_sha256.as_deref(), Some(expected.as_str()));
            accepted += 1;
        }
    }
    assert_eq!(accepted, 1, "correction must be accepted exactly once");
}

fn run_finished_count(dir: &RunDir) -> usize {
    wf_store::read_events(dir).map_or(0, |events| {
        events
            .iter()
            .filter(|event| matches!(event, RunEvent::RunFinished { .. }))
            .count()
    })
}
