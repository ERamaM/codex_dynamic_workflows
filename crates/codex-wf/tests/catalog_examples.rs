#![allow(clippy::unwrap_used, clippy::too_many_lines)] // Offline QuickJS example fixtures and assertions only.
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use wf_core::{AgentOutcome, AgentSpec, Limits, RunStatus, WorktreeInfo};
use wf_engine::{
    RepoFuture, RepoProvider, RepoRequest, RunInput, RunOutput, Scheduler, parse_script,
    run_workflow,
};

#[derive(Default)]
struct ExampleRepo;

impl RepoProvider for ExampleRepo {
    fn read(&self, request: RepoRequest) -> RepoFuture<'_> {
        Box::pin(async move {
            match request {
                RepoRequest::GitStatus => Ok(json!({
                    "prefix": "",
                    "head": "fixture",
                    "dirty": false,
                    "files": []
                })),
                RepoRequest::Glob { .. } => Ok(json!(["src/parse.rs"])),
                RepoRequest::Read { path, .. } => Ok(json!({
                    "path": path,
                    "content": "fn parse() {}\n",
                    "bytes": 14,
                    "totalLines": 1,
                    "truncated": false
                })),
                _ => Ok(Value::Null),
            }
        })
    }

    fn worktree_diff(&self, _tree: WorktreeInfo, _: usize) -> RepoFuture<'_> {
        Box::pin(async move {
            Ok(json!({
                "target": "fixture",
                "content": "diff --git a/src/parse.rs b/src/parse.rs\n@@ -1,1 +1,1 @@\n-old\n+new\n",
                "stat": "1 file changed",
                "bytes": 62,
                "empty": false,
                "truncated": false,
                "files": ["src/parse.rs"]
            }))
        })
    }
}

struct ExampleBackend {
    trees: std::path::PathBuf,
    requests: Mutex<Vec<AgentSpec>>,
    counter: AtomicUsize,
}

impl ExampleBackend {
    fn make_tree(&self, prefix: &str) -> WorktreeInfo {
        let index = self.counter.fetch_add(1, Ordering::SeqCst);
        let name = format!("{prefix}-{index}");
        let path = self.trees.join(&name);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("tracked-fixture.txt"), "fixture").unwrap();
        WorktreeInfo {
            path,
            branch: format!("codex-wf/example/{name}"),
            base_commit: Some("fixture".into()),
            changed: true,
            snapshot: None,
        }
    }

    fn requests(&self) -> Vec<AgentSpec> {
        self.requests.lock().unwrap().clone()
    }
}

fn prompt_task(prompt: &str) -> Option<(Value, String)> {
    let value: Value = serde_json::from_str(prompt).ok()?;
    let task = value.get("task")?.as_str()?.to_owned();
    Some((value, task))
}

impl wf_core::AgentBackend for ExampleBackend {
    fn run(
        &self,
        spec: AgentSpec,
        _: tokio::sync::mpsc::Sender<wf_core::AgentEvent>,
        _: tokio_util::sync::CancellationToken,
    ) -> wf_core::BackendFuture<'_, AgentOutcome> {
        Box::pin(async move {
            self.requests.lock().unwrap().push(spec.clone());
            let structured = prompt_task(&spec.prompt);
            let mut worktree = None;
            let response = match structured {
                Some((prompt, task)) if task == "coverage-audit" => {
                    let files: Vec<String> = prompt["files"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|file| format!(".\\{}", file.as_str().unwrap().replace('/', "\\")))
                        .collect();
                    let first = files
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "src/parse.rs".into());
                    json!({
                        "inspected": files,
                        "findings": [{
                            "file": first,
                            "line": 7,
                            "summary": "Blank parser input fails",
                            "evidence": "The fixture parser does not check empty input."
                        }],
                        "omissions": []
                    })
                }
                Some((prompt, task)) if task == "adjust" => {
                    let round = prompt["round"].as_u64().unwrap_or(1);
                    worktree = Some(self.make_tree(&format!("adjust-{round}")));
                    if round == 1 {
                        json!({
                            "summary": "First attempt still fails",
                            "testsPassed": false,
                            "verification": "focused parser test failed with empty input"
                        })
                    } else {
                        json!({
                            "summary": "Added empty-input guard",
                            "testsPassed": true,
                            "verification": "cargo test passed two focused parser tests"
                        })
                    }
                }
                Some((_, task)) if task == "verify-fix" => {
                    json!({"approved": true, "reason": "Patch is scoped and tests pass"})
                }
                _ if spec.prompt.contains("Review task migrate-") => {
                    json!({"approved": true, "reason": "Migration matches the acceptance criteria"})
                }
                _ if spec.prompt.contains("Task migrate-") => {
                    worktree = Some(self.make_tree("migrate"));
                    json!({
                        "result": "Migrated files in isolated worktree",
                        "evidence": ["src/parse.rs"]
                    })
                }
                _ => unreachable!("unexpected example task: {}", spec.prompt),
            };
            AgentOutcome::Completed {
                text: response.to_string(),
                value: None,
                worktree,
            }
        })
    }
}

async fn run_example(name: &str, args: Value, fixture: &Path) -> (RunOutput, Arc<ExampleBackend>) {
    let source = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(format!("{name}.js")),
    )
    .unwrap();
    let parsed = parse_script(&source).unwrap();
    let state = fixture.join("state");
    let backend = Arc::new(ExampleBackend {
        trees: fixture.join("trees"),
        requests: Mutex::new(vec![]),
        counter: AtomicUsize::new(0),
    });
    let limits = Limits::default();
    let scheduler = Scheduler::new(backend.clone(), limits.clone(), None)
        .unwrap()
        .with_repo_provider(Arc::new(ExampleRepo))
        .with_agent_types(
            Arc::new(wf_store::AgentTypes::new(
                state,
                fixture.into(),
                codex_wf::embedded::AGENT_TYPES,
            )),
            parsed.meta.sandbox,
        );
    let output = run_workflow(
        RunInput {
            root_identity: None,
            script: parsed,
            args,
            budget_total: None,
            limits,
        },
        Arc::new(scheduler),
    )
    .await;
    assert_eq!(output.status, RunStatus::Completed, "{output:?}");
    (output, backend)
}

#[test]
fn examples_generator_covers_all_four_runnable_workflows() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let generator = std::fs::read_to_string(root.join("generate-manifests.py")).unwrap();
    for name in [
        "teams",
        "coverage-audit",
        "iterative-fix",
        "parallel-migration",
    ] {
        let source = std::fs::read_to_string(root.join(format!("{name}.js"))).unwrap();
        let parsed = parse_script(&source).unwrap();
        assert_eq!(parsed.meta.name, name);
        assert!(parsed.meta.args_schema.is_some(), "{name}");
        assert!(generator.contains(&format!("\"{name}\": {{")), "{name}");
        assert!(root.join(format!("{name}.js")).is_file(), "{name}");
    }
    for key in [
        "manifestVersion",
        "minEngine",
        "entry",
        "files",
        "argsSchema",
        "capabilities",
        "sandbox",
        "provenance",
        "dependencies",
        "license",
        "description",
        "tags",
        "example",
    ] {
        assert!(generator.contains(&format!("\"{key}\"")), "{key}");
    }
}

#[tokio::test]
async fn coverage_audit_example_reports_inspected_coverage_and_findings() {
    let fixture = tempfile::tempdir().unwrap();
    let (output, backend) = run_example(
        "coverage-audit",
        json!({"paths": ["src"], "focus": "parser"}),
        fixture.path(),
    )
    .await;
    assert_eq!(output.result["status"], "completed", "{}", output.result);
    assert_eq!(output.result["findings"][0]["file"], "src/parse.rs");
    assert_eq!(output.result["paths"][0]["inspected"], 1);
    assert_eq!(output.result["coverage"]["files"], 1);
    let requests = backend.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].sandbox, wf_core::SandboxMode::ReadOnly);
    assert_eq!(requests[0].agent_type.as_deref(), Some("code-reviewer"));
}

#[tokio::test]
async fn iterative_fix_example_stops_after_first_passing_round() {
    let fixture = tempfile::tempdir().unwrap();
    let (output, backend) = run_example(
        "iterative-fix",
        json!({
            "goal": "Fix the parser test",
            "paths": ["src"],
            "testCommand": "cargo test",
            "maxRounds": 3
        }),
        fixture.path(),
    )
    .await;
    assert_eq!(output.result["status"], "completed", "{}", output.result);
    assert_eq!(output.result["acceptedRound"], 2);
    assert_eq!(output.result["attempts"].as_array().unwrap().len(), 2);
    assert_eq!(output.result["finalPatch"]["files"][0], "src/parse.rs");
    assert_eq!(output.result["review"]["approved"], true);
    let requests = backend.requests();
    assert_eq!(requests.len(), 3);
    for request in &requests[..2] {
        assert_eq!(request.sandbox, wf_core::SandboxMode::WorkspaceWrite);
        assert_eq!(request.isolation, Some(wf_core::Isolation::Worktree));
    }
    assert_eq!(requests[2].sandbox, wf_core::SandboxMode::ReadOnly);
    assert_eq!(requests[2].agent_type.as_deref(), Some("code-reviewer"));
}

#[tokio::test]
async fn iterative_fix_example_respects_explicit_round_limit() {
    let fixture = tempfile::tempdir().unwrap();
    let (output, backend) = run_example(
        "iterative-fix",
        json!({"goal": "Fix the parser test", "paths": ["src"], "maxRounds": 1}),
        fixture.path(),
    )
    .await;
    assert_eq!(output.result["status"], "incomplete", "{}", output.result);
    assert_eq!(output.result["acceptedRound"], Value::Null);
    assert_eq!(output.result["attempts"].as_array().unwrap().len(), 1);
    assert_eq!(backend.requests().len(), 1);
    assert!(
        output.result["coverage"]["failures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|failure| failure["reason"] == "bounded")
    );
}

#[tokio::test]
async fn parallel_migration_example_uses_team_worktrees_and_independent_review() {
    let fixture = tempfile::tempdir().unwrap();
    let (output, backend) = run_example(
        "parallel-migration",
        json!({
            "goal": "Move parser modules to the new package layout",
            "groups": [
                {"name": "parser", "paths": ["src"]},
                {"name": "docs", "paths": ["docs"]}
            ],
            "verifyCommand": "cargo test --offline -p parser"
        }),
        fixture.path(),
    )
    .await;
    assert_eq!(output.result["status"], "completed", "{}", output.result);
    assert_eq!(output.result["groups"].as_array().unwrap().len(), 2);
    for group in output.result["groups"].as_array().unwrap() {
        assert_eq!(group["review"]["approved"], true, "{group}");
        assert_eq!(
            group["migration"]["result"],
            "Migrated files in isolated worktree"
        );
    }
    for task in output.result["board"]["tasks"].as_array().unwrap() {
        assert_eq!(task["state"], "done", "{task}");
    }
    let requests = backend.requests();
    assert_eq!(requests.len(), 4);
    let work: Vec<_> = requests
        .iter()
        .filter(|request| request.sandbox == wf_core::SandboxMode::WorkspaceWrite)
        .collect();
    let reviews: Vec<_> = requests
        .iter()
        .filter(|request| request.sandbox == wf_core::SandboxMode::ReadOnly)
        .collect();
    assert_eq!(work.len(), 2);
    assert_eq!(reviews.len(), 2);
    for request in work {
        assert_eq!(request.isolation, Some(wf_core::Isolation::Worktree));
        assert_eq!(request.agent_type.as_deref(), Some("general-purpose"));
    }
    for request in reviews {
        assert!(request.isolation.is_none());
        assert_eq!(request.agent_type.as_deref(), Some("code-reviewer"));
    }
}
