#![allow(clippy::unwrap_used, clippy::needless_pass_by_value)] // Deterministic in-memory fixtures and assertions only.

use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use wf_core::{
    AgentOutcome, AgentTypeDef, AgentTypeRegistry, Limits, SandboxMode, WorktreeInfo,
    fake::{FakeBackend, FakePlan},
};
use wf_engine::{
    RepoFuture, RepoProvider, RepoRequest, RunInput, RunOutput, RunStatus, Scheduler, parse_script,
    run_workflow,
};

const SOURCE: &str = include_str!("../../../assets/workflows/ultracode.js");

struct Types;

impl AgentTypeRegistry for Types {
    fn resolve(&self, name: &str) -> Result<AgentTypeDef, String> {
        if !matches!(name, "plan" | "general-purpose" | "code-reviewer") {
            return Err(format!("unknown agent type: {name}"));
        }
        Ok(AgentTypeDef {
            name: name.into(),
            description: "fixture".into(),
            instructions: "fixture".into(),
            model: None,
            effort: None,
            sandbox: None,
            source: "test".into(),
            digest: name.into(),
        })
    }
}

struct FixtureRepo {
    files: Vec<String>,
    calls: Arc<AtomicUsize>,
}

impl FixtureRepo {
    fn new(files: &[&str]) -> (Self, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        (
            Self {
                files: files.iter().map(|file| (*file).to_owned()).collect(),
                calls: calls.clone(),
            },
            calls,
        )
    }
}

impl RepoProvider for FixtureRepo {
    fn read(&self, request: RepoRequest) -> RepoFuture<'_> {
        let files = self.files.clone();
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            match request {
                RepoRequest::ListFiles {
                    dir, max_results, ..
                } => {
                    let prefix = dir.replace('\\', "/");
                    let prefix = prefix.trim_matches('/');
                    let mut listed: Vec<String> = files
                        .into_iter()
                        .filter(|file| {
                            prefix.is_empty()
                                || prefix == "."
                                || file == prefix
                                || file.starts_with(&format!("{prefix}/"))
                        })
                        .collect();
                    listed.truncate(max_results);
                    Ok(json!(listed))
                }
                other => Err(format!("unexpected repo request: {other:?}")),
            }
        })
    }
}

struct Harness {
    output: RunOutput,
    backend: Arc<FakeBackend>,
    repo_calls: usize,
}

async fn run(files: &[&str], plans: Vec<FakePlan>, args: Value) -> Harness {
    let backend = Arc::new(FakeBackend::new(plans));
    let (repo, repo_calls) = FixtureRepo::new(files);
    let scheduler = Arc::new(
        Scheduler::new(
            backend.clone(),
            Limits {
                max_concurrent: 6,
                ..Limits::default()
            },
            None,
        )
        .unwrap()
        .with_repo_provider(Arc::new(repo))
        .with_agent_types(Arc::new(Types), SandboxMode::WorkspaceWrite),
    );
    let output = run_workflow(
        RunInput {
            root_identity: None,
            script: parse_script(SOURCE).unwrap(),
            args,
            budget_total: None,
            limits: Limits::default(),
        },
        scheduler,
    )
    .await;
    Harness {
        output,
        backend,
        repo_calls: repo_calls.load(Ordering::SeqCst),
    }
}

fn completed(value: Value) -> FakePlan {
    completed_with_delay(value, Duration::ZERO)
}

fn completed_with_delay(value: Value, delay: Duration) -> FakePlan {
    FakePlan {
        delay,
        events: vec![],
        outcome: AgentOutcome::Completed {
            text: value.to_string(),
            value: None,
            worktree: None,
        },
    }
}

fn work_plan(inspected: &[&str], findings: Value, tests_passed: bool, sampled: bool) -> FakePlan {
    let result = json!({
        "inspected": inspected,
        "findings": findings,
        "testsPassed": tests_passed,
        "sampled": sampled,
    });
    completed(json!({"result": result.to_string(), "evidence": ["local fixture evidence"]}))
}

fn write_work_plan(inspected: &[&str]) -> FakePlan {
    let result = json!({
        "inspected": inspected,
        "findings": [],
        "testsPassed": true,
        "sampled": false,
    });
    let mut plan =
        completed(json!({"result": result.to_string(), "evidence": ["isolated change"]}));
    if let AgentOutcome::Completed { worktree, .. } = &mut plan.outcome {
        *worktree = Some(WorktreeInfo {
            base_commit: None,
            path: PathBuf::from("worktrees/agent-1"),
            branch: "wf/agent-1".into(),
            changed: true,
            snapshot: None,
        });
    }
    plan
}

fn review(approved: bool, reason: &str) -> FakePlan {
    completed(json!({"approved": approved, "reason": reason}))
}

fn task(id: &str, role: &str, paths: &[&str], write: bool) -> Value {
    json!({
        "id": id,
        "title": format!("Task {id}"),
        "dependsOn": [],
        "role": role,
        "paths": paths,
        "acceptance": ["criterion is verified"],
        "write": write,
    })
}

fn plan_plan(tasks: Value) -> FakePlan {
    completed(json!({
        "planVersion": 1,
        "tasks": tasks,
        "outputs": ["report"],
        "evidence": ["local fixture evidence"],
        "stop": false,
    }))
}

fn review_args(mode: &str, extra: Value) -> Value {
    let mut args = json!({
        "goal": "Audit the fixture",
        "scope": ["src"],
        "constraints": ["stay local"],
        "acceptance": ["report findings with evidence"],
        "mode": mode,
    });
    if let (Some(target), Some(values)) = (args.as_object_mut(), extra.as_object()) {
        for (key, value) in values {
            target.insert(key.clone(), value.clone());
        }
    }
    args
}

fn finding(file: &str, fingerprint: &str, scenario: &str) -> Value {
    json!({
        "file": file,
        "startLine": 2,
        "endLine": 4,
        "fingerprint": fingerprint,
        "scenario": scenario,
        "evidence": "fixture line evidence",
    })
}

fn request_with<'a>(requests: &'a [wf_core::AgentSpec], label: &str) -> &'a wf_core::AgentSpec {
    requests
        .iter()
        .find(|request| request.label.as_deref() == Some(label))
        .unwrap()
}

#[tokio::test]
async fn denies_repository_escape_in_args_before_inventory_or_agents() {
    let harness = run(
        &["src/a.txt"],
        vec![],
        review_args("review", json!({"scope": ["src/../outside"]})),
    )
    .await;
    assert!(matches!(harness.output.status, RunStatus::Failed { .. }));
    assert_eq!(harness.repo_calls, 0);
    assert_eq!(harness.backend.requests().unwrap().len(), 0);
}

#[tokio::test]
async fn planner_schema_failure_gets_one_manual_repair_without_schema_retries() {
    let hostile = json!({
        "planVersion": 1,
        "tasks": [task("t1", "general-purpose", &["src/a.txt"], false)],
        "outputs": ["report"],
        "evidence": ["local fixture evidence"],
        "stop": false,
        "sandbox": "workspace-write",
    });
    let harness = run(
        &["src/a.txt"],
        vec![
            completed(hostile),
            plan_plan(json!([task(
                "t1",
                "general-purpose",
                &["src/a.txt"],
                false
            )])),
            work_plan(&["src/a.txt"], json!([]), true, false),
            review(true, "verified"),
        ],
        review_args(
            "review",
            json!({"model": "fixture-model", "distribution": {"workers": 2, "parallelism": 1}}),
        ),
    )
    .await;
    assert_eq!(
        harness.output.status,
        RunStatus::Completed,
        "{:?}",
        harness.output
    );
    let result = &harness.output.result;
    assert_eq!(result["verdict"], json!("complete"));
    assert_eq!(result["findings"], json!([]));
    let attempts = result["attempts"].as_array().unwrap();
    assert!(
        attempts
            .iter()
            .any(|item| item["stage"] == json!("plan") && item["outcome"] == json!("invalid"))
    );
    assert!(
        attempts
            .iter()
            .any(|item| item["stage"] == json!("plan") && item["outcome"] == json!("accepted"))
    );
    let requests = harness.backend.requests().unwrap();
    assert_eq!(requests.len(), 4);
    assert_eq!(requests[0].agent_type.as_deref(), Some("plan"));
    assert!(requests[0].schema.is_none());
    assert!(requests[1].schema.is_none());
    assert_eq!(requests[1].label.as_deref(), Some("Plan repair"));
    assert_eq!(requests[0].sandbox, SandboxMode::ReadOnly);
    assert_eq!(requests[0].model.as_deref(), Some("fixture-model"));
    let work = request_with(&requests, "Work t1");
    assert!(work.schema.is_some());
    assert_eq!(work.agent_type.as_deref(), Some("general-purpose"));
    assert_eq!(work.model.as_deref(), Some("fixture-model"));
    let verify = request_with(&requests, "Review t1");
    assert_eq!(verify.agent_type.as_deref(), Some("code-reviewer"));
    assert_eq!(verify.sandbox, SandboxMode::ReadOnly);
    // A hostile extra plan field must not reach team.create; one repair is enough.
    assert_eq!(result["planHistory"][0]["revision"], json!(1));
}

#[tokio::test]
async fn plan_reference_outside_scope_is_denied_after_exactly_one_repair() {
    let escaped = task("t1", "general-purpose", &["src/../secret.txt"], false);
    let outside = task("t1", "general-purpose", &["other/a.txt"], false);
    let harness = run(
        &["src/a.txt"],
        vec![plan_plan(json!([escaped])), plan_plan(json!([outside]))],
        review_args("review", json!({})),
    )
    .await;
    assert_eq!(
        harness.output.status,
        RunStatus::Completed,
        "{:?}",
        harness.output
    );
    let result = &harness.output.result;
    assert_eq!(result["verdict"], json!("incomplete"));
    let requests = harness.backend.requests().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        requests
            .iter()
            .all(|request| request.agent_type.as_deref() == Some("plan"))
    );
    assert!(requests.iter().all(|request| request.schema.is_none()));
    let omissions = result["omissions"].as_array().unwrap();
    assert!(omissions.iter().any(|entry| {
        entry["reason"]
            .as_str()
            .unwrap()
            .contains("outside the requested scope")
    }));
}

#[tokio::test]
async fn requested_parallel_distribution_runs_independent_wave_and_stays_read_only_in_review() {
    let harness = run(
        &["src/a.txt", "src/b.txt"],
        vec![
            plan_plan(json!([
                task("t1", "worker-1", &["src/a.txt"], false),
                task("t2", "worker-2", &["src/b.txt"], false),
            ])),
            completed_with_delay(
                json!({
                    "result": json!({
                        "inspected": ["src/a.txt", "src/b.txt"],
                        "findings": [],
                        "testsPassed": true,
                        "sampled": false,
                    }).to_string(),
                    "evidence": ["both files read"],
                }),
                Duration::from_millis(40),
            ),
            completed_with_delay(
                json!({
                    "result": json!({
                        "inspected": ["src/a.txt", "src/b.txt"],
                        "findings": [],
                        "testsPassed": true,
                        "sampled": false,
                    }).to_string(),
                    "evidence": ["both files read"],
                }),
                Duration::from_millis(40),
            ),
            review(true, "ok"),
            review(true, "ok"),
        ],
        review_args(
            "review",
            json!({"model": "fixture-model", "distribution": {"workers": 2, "parallelism": 2}}),
        ),
    )
    .await;
    assert_eq!(
        harness.output.status,
        RunStatus::Completed,
        "{:?}",
        harness.output
    );
    let result = &harness.output.result;
    assert_eq!(result["verdict"], json!("complete"));
    assert_eq!(
        result["distribution"],
        json!({"workers": 2, "parallelism": 2})
    );
    assert_eq!(result["coverage"]["complete"], json!(true));
    let tasks = result["coverage"]["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 2);
    assert!(tasks.iter().all(|task| task["state"] == json!("done")));
    assert!(
        harness.backend.max_active() >= 2,
        "independent tasks should overlap"
    );
    let requests = harness.backend.requests().unwrap();
    assert_eq!(requests.len(), 5);
    assert!(
        requests
            .iter()
            .all(|request| request.sandbox == SandboxMode::ReadOnly)
    );
    assert_eq!(requests[0].agent_type.as_deref(), Some("plan"));
    assert_eq!(
        request_with(&requests, "Work t1").agent_type.as_deref(),
        Some("general-purpose")
    );
    assert_eq!(
        request_with(&requests, "Work t2").agent_type.as_deref(),
        Some("general-purpose")
    );
    assert_eq!(
        request_with(&requests, "Review t1").agent_type.as_deref(),
        Some("code-reviewer")
    );
    assert_eq!(
        request_with(&requests, "Review t2").agent_type.as_deref(),
        Some("code-reviewer")
    );
    assert_eq!(
        request_with(&requests, "Review t1").model.as_deref(),
        Some("fixture-model")
    );
}

#[tokio::test]
async fn dependency_wave_is_sequential_and_implement_uses_workspace_write_only_for_work() {
    let dependent = {
        let mut value = task("t2", "general-purpose", &["src/a.txt"], true);
        value["dependsOn"] = json!(["t1"]);
        value
    };
    let harness = run(
        &["src/a.txt"],
        vec![
            plan_plan(json!([
                task("t1", "general-purpose", &["src/a.txt"], false),
                dependent,
            ])),
            work_plan(&["src/a.txt"], json!([]), true, false),
            review(true, "ok"),
            write_work_plan(&["src/a.txt"]),
            review(true, "ok"),
        ],
        review_args(
            "implement",
            json!({"distribution": {"workers": 2, "parallelism": 2}}),
        ),
    )
    .await;
    assert_eq!(
        harness.output.status,
        RunStatus::Completed,
        "{:?}",
        harness.output
    );
    let result = &harness.output.result;
    assert_eq!(result["verdict"], json!("complete"));
    assert_eq!(harness.backend.max_active(), 1);
    let requests = harness.backend.requests().unwrap();
    let labels: Vec<&str> = requests
        .iter()
        .filter_map(|request| request.label.as_deref())
        .collect();
    assert_eq!(
        labels,
        vec!["Plan", "Work t1", "Review t1", "Work t2", "Review t2"]
    );
    let write_work = request_with(&requests, "Work t2");
    assert_eq!(write_work.sandbox, SandboxMode::WorkspaceWrite);
    assert_eq!(write_work.isolation, Some(wf_core::Isolation::Worktree));
    assert_eq!(write_work.agent_type.as_deref(), Some("general-purpose"));
    for label in ["Plan", "Work t1", "Review t1", "Review t2"] {
        let request = request_with(&requests, label);
        assert_eq!(request.sandbox, SandboxMode::ReadOnly, "{label}");
    }
}

#[tokio::test]
async fn uninspected_scope_file_is_omitted_and_prevents_complete_verdict() {
    let harness = run(
        &["src/a.txt", "src/b.txt"],
        vec![
            plan_plan(json!([task("t1", "general-purpose", &["src"], false)])),
            work_plan(&["src/a.txt"], json!([]), true, false),
            review(true, "ok"),
        ],
        review_args("review", json!({})),
    )
    .await;
    assert_eq!(
        harness.output.status,
        RunStatus::Completed,
        "{:?}",
        harness.output
    );
    let result = &harness.output.result;
    assert_eq!(result["verdict"], json!("incomplete"));
    assert_eq!(result["coverage"]["complete"], json!(false));
    assert_eq!(result["coverage"]["scope"][0]["state"], json!("inspected"));
    assert_eq!(result["coverage"]["inspected"], json!(["src/a.txt"]));
    let omissions = result["omissions"].as_array().unwrap();
    assert!(
        omissions
            .iter()
            .any(|entry| entry["kind"] == json!("file") && entry["path"] == json!("src/b.txt"))
    );
}

#[tokio::test]
async fn failed_tests_and_sampling_prevent_exhaustive_verdict() {
    let harness = run(
        &["src/a.txt"],
        vec![
            plan_plan(json!([task(
                "t1",
                "general-purpose",
                &["src/a.txt"],
                false
            )])),
            work_plan(
                &["src/a.txt"],
                json!([finding("src/a.txt", "fp-1", "failure")]),
                false,
                true,
            ),
            review(true, "truthfully reported"),
        ],
        review_args("review", json!({})),
    )
    .await;
    assert_eq!(
        harness.output.status,
        RunStatus::Completed,
        "{:?}",
        harness.output
    );
    let result = &harness.output.result;
    assert_eq!(result["verdict"], json!("incomplete"));
    assert_eq!(result["coverage"]["complete"], json!(false));
    assert_eq!(result["findings"].as_array().unwrap().len(), 1);
    let omissions = result["omissions"].as_array().unwrap();
    assert!(
        omissions
            .iter()
            .any(|entry| entry["reason"].as_str().unwrap().contains("tests failed"))
    );
    assert!(
        omissions
            .iter()
            .any(|entry| entry["reason"].as_str().unwrap().contains("sampling"))
    );
}

#[tokio::test]
async fn duplicate_findings_are_consolidated_without_votes() {
    let dependent = {
        let mut value = task("t2", "general-purpose", &["src/a.txt"], false);
        value["dependsOn"] = json!(["t1"]);
        value
    };
    let finding = finding("src/a.txt", "fp-duplicate", "same concrete failure");
    let harness = run(
        &["src/a.txt"],
        vec![
            plan_plan(json!([
                task("t1", "general-purpose", &["src/a.txt"], false),
                dependent,
            ])),
            work_plan(&["src/a.txt"], json!([finding.clone()]), true, false),
            review(true, "ok"),
            work_plan(&["src/a.txt"], json!([finding]), true, false),
            review(true, "ok"),
        ],
        review_args(
            "review",
            json!({"distribution": {"workers": 2, "parallelism": 2}}),
        ),
    )
    .await;
    assert_eq!(
        harness.output.status,
        RunStatus::Completed,
        "{:?}",
        harness.output
    );
    let result = &harness.output.result;
    assert_eq!(result["verdict"], json!("complete"));
    assert_eq!(result["findings"].as_array().unwrap().len(), 1);
    assert_eq!(result["findings"][0]["fingerprint"], json!("fp-duplicate"));
}

#[tokio::test]
async fn contradictory_duplicate_finding_is_incomplete_bounded_and_rejected_revision_never_mixes() {
    let dependent = {
        let mut value = task("t2", "general-purpose", &["src/a.txt"], false);
        value["dependsOn"] = json!(["t1"]);
        value
    };
    let first = finding("src/a.txt", "fp-conflict", "scenario one");
    let second = finding("src/a.txt", "fp-conflict", "scenario two");
    let harness = run(
        &["src/a.txt"],
        vec![
            plan_plan(json!([
                task("t1", "general-purpose", &["src/a.txt"], false),
                dependent,
            ])),
            work_plan(&["src/a.txt"], json!([first]), true, false),
            review(true, "ok"),
            work_plan(&["src/a.txt"], json!([second]), true, false),
            review(true, "ok"),
        ],
        review_args("review", json!({})),
    )
    .await;
    assert_eq!(
        harness.output.status,
        RunStatus::Completed,
        "{:?}",
        harness.output
    );
    let result = &harness.output.result;
    assert_eq!(result["verdict"], json!("incomplete"));
    assert_eq!(result["coverage"]["complete"], json!(false));
    let omissions = result["omissions"].as_array().unwrap();
    assert!(omissions.iter().any(|entry| {
        entry["reason"]
            .as_str()
            .unwrap()
            .contains("contradictory scenarios")
    }));
}

#[tokio::test]
async fn replan_attempting_write_escalation_is_rejected_without_running_mixed_tasks() {
    let escalated = task("t1", "general-purpose", &["src/a.txt"], true);
    let harness = run(
        &["src/a.txt"],
        vec![
            plan_plan(json!([task(
                "t1",
                "general-purpose",
                &["src/a.txt"],
                false
            )])),
            work_plan(&["src/a.txt"], json!([]), true, false),
            review(false, "not enough evidence"),
            plan_plan(json!([escalated])),
        ],
        review_args(
            "implement",
            json!({"distribution": {"workers": 1, "parallelism": 1}}),
        ),
    )
    .await;
    assert_eq!(
        harness.output.status,
        RunStatus::Completed,
        "{:?}",
        harness.output
    );
    let result = &harness.output.result;
    assert_eq!(result["verdict"], json!("incomplete"));
    let requests = harness.backend.requests().unwrap();
    assert_eq!(requests.len(), 4);
    assert!(
        requests
            .iter()
            .all(|request| request.sandbox == SandboxMode::ReadOnly)
    );
    let omissions = result["omissions"].as_array().unwrap();
    assert!(omissions.iter().any(|entry| {
        entry["reason"]
            .as_str()
            .unwrap()
            .contains("write permissions")
    }));
    assert_eq!(result["coverage"]["tasks"][0]["state"], json!("ready"));
}

#[tokio::test]
async fn two_rounds_without_new_evidence_stop_replanning_before_unbounded_loop() {
    let second_task = {
        let mut value = task("t1", "general-purpose", &["src/a.txt"], false);
        value["acceptance"] = json!(["criterion is verified again"]);
        value
    };
    let harness = run(
        &["src/a.txt"],
        vec![
            plan_plan(json!([task(
                "t1",
                "general-purpose",
                &["src/a.txt"],
                false
            )])),
            work_plan(&["src/a.txt"], json!([]), true, false),
            review(false, "rejected once"),
            plan_plan(json!([second_task])),
            work_plan(&["src/a.txt"], json!([]), true, false),
            review(false, "rejected twice"),
        ],
        review_args(
            "review",
            json!({"distribution": {"workers": 1, "parallelism": 1}}),
        ),
    )
    .await;
    assert_eq!(
        harness.output.status,
        RunStatus::Completed,
        "{:?}",
        harness.output
    );
    let result = &harness.output.result;
    assert_eq!(result["verdict"], json!("incomplete"));
    assert_eq!(harness.backend.requests().unwrap().len(), 6, "{result}");
    let omissions = result["omissions"].as_array().unwrap();
    assert!(omissions.iter().any(|entry| {
        entry["reason"]
            .as_str()
            .unwrap()
            .contains("two rounds without new evidence")
    }));
}
