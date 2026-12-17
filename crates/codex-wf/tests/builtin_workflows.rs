#![allow(clippy::unwrap_used)] // Temporary selection fixtures and parser assertions only.
use clap::Parser;
use codex_wf::{
    cli::Cli,
    mcp::{RunWorkflowRequest, inspect_workflow},
};
fn prepare(root: &std::path::Path, cwd: &std::path::Path) -> codex_wf::mcp::ValidatedWorkflow {
    inspect_workflow(
        root,
        RunWorkflowRequest {
            script: None,
            script_path: None,
            name: Some("code-review".into()),
            args: Some(serde_json::json!({"level":"low"})),
            cwd: Some(cwd.into()),
            budget: None,
            resume_from: None,
            ..RunWorkflowRequest::default()
        },
    )
    .unwrap()
}
#[test]
fn run_requires_script_or_name() {
    assert!(Cli::try_parse_from(["codex-wf", "run"]).is_err());
    assert!(Cli::try_parse_from(["codex-wf", "run", "--name", "code-review"]).is_ok());
    assert!(Cli::try_parse_from(["codex-wf", "run", "script.js"]).is_ok());
    assert!(
        Cli::try_parse_from(["codex-wf", "run", "script.js", "--name", "code-review"]).is_err()
    );
}

#[test]
fn new_cli_and_mcp_runs_have_no_token_budget_by_default() {
    let cli = Cli::try_parse_from(["codex-wf", "run", "--name", "code-review"]).unwrap();
    assert!(matches!(
        cli.command,
        codex_wf::cli::Command::Run { budget: None, .. }
    ));
    let temp = tempfile::tempdir().unwrap();
    let request: RunWorkflowRequest = serde_json::from_value(serde_json::json!({
        "name":"code-review", "cwd":temp.path(), "args":{"level":"high"}
    }))
    .unwrap();
    let root = temp.path().join("state");
    let prepared = inspect_workflow(&root, request).unwrap();
    assert!(prepared.preview.contains("Budget (tokens): unlimited"));
    let id = prepared.launch(|_| Ok(42)).unwrap();
    let dir = codex_wf::commands::select_run(&root, Some(&id)).unwrap();
    assert_eq!(
        codex_wf::runner::RunConfig::load(&dir).unwrap().budget,
        None
    );
}
#[test]
fn project_code_review_overrides_builtin_and_preview_shows_origin() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("state");
    let cwd = temp.path().join("repo");
    std::fs::create_dir(&cwd).unwrap();
    let builtin = prepare(&root, &cwd);
    assert!(builtin.preview.contains("Origin: builtin"));
    let saved = cwd.join(".codex-wf/workflows");
    std::fs::create_dir_all(&saved).unwrap();
    std::fs::write(saved.join("code-review.js"),"export const meta={name:'project-review',description:'Project override',sandbox:'workspace-write'};return 4;").unwrap();
    let project = prepare(&root, &cwd);
    assert!(project.preview.contains("Origin: project:"));
    assert!(project.preview.contains("WorkspaceWrite"));
    assert!(
        project
            .preview
            .contains("WARNING: overrides the builtin code-review workflow")
    );
}
#[test]
fn embedded_code_review_matches_repo_file() {
    assert_eq!(
        codex_wf::embedded::CODE_REVIEW_WORKFLOW,
        include_str!("../../../assets/workflows/code-review.js")
    );
}

#[test]
fn legacy_builtin_metadata_does_not_warn_about_an_override() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("state");
    let cwd = temp.path().join("repo");
    std::fs::create_dir(&cwd).unwrap();
    let prepared = prepare(&root, &cwd);
    let id = prepared.launch(|_| Ok(42)).unwrap();
    let dir = codex_wf::commands::select_run(&root, Some(&id)).unwrap();
    let mut config = codex_wf::runner::RunConfig::load(&dir).unwrap();
    // Existing runs keep their original serialized origin, even after UI translation.
    config.source_origin = Some("incluido".into());
    std::fs::write(
        dir.path().join("run.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    let preview = codex_wf::commands::preview(&dir, false).unwrap();
    assert!(preview.contains("Origin: incluido"));
    assert!(!preview.contains("overrides the builtin code-review workflow"));
}

#[test]
fn builtin_code_review_phases_are_english() {
    let parsed = wf_engine::parse_script(codex_wf::embedded::CODE_REVIEW_WORKFLOW).unwrap();
    let titles: Vec<_> = parsed
        .meta
        .phases
        .iter()
        .map(|phase| phase.title.as_str())
        .collect();
    assert_eq!(titles, ["Scope", "Review", "Verification", "Report"]);
}

fn assert_strict_output(schema: &serde_json::Value) {
    match schema {
        serde_json::Value::Object(fields) => {
            if let Some(properties) = fields
                .get("properties")
                .and_then(serde_json::Value::as_object)
            {
                assert_eq!(schema["additionalProperties"], false, "{schema}");
                let required = schema["required"].as_array().unwrap();
                assert_eq!(required.len(), properties.len(), "{schema}");
                assert!(
                    properties
                        .keys()
                        .all(|name| required.iter().any(|key| key == name)),
                    "{schema}"
                );
            }
            for value in fields.values() {
                assert_strict_output(value);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                assert_strict_output(item);
            }
        }
        _ => {}
    }
}

#[tokio::test]
async fn all_builtin_workflow_schemas_satisfy_openai_strict_required_properties() {
    use serde_json::json;
    let fixture = tempfile::tempdir().unwrap();
    for (workflow, args, expected_stages) in [
        ("code-review", json!({"level":"medium"}), 2),
        ("bug-hunt", json!({"paths":["src"]}), 2),
        (
            "refactor-worktrees",
            json!({"goal":"Simplify parsing","groups":[{"name":"parse","paths":["src"]}]}),
            2,
        ),
        ("test-coverage", json!({"paths":["src"]}), 3),
        (
            "deep-research",
            json!({"question":"Where is parsing implemented?","areas":["src"]}),
            2,
        ),
    ] {
        let (_, backend) = run_catalog(workflow, args, fixture.path(), None).await;
        let requests = backend.requests.lock().unwrap();
        let stages: std::collections::BTreeSet<_> = requests
            .iter()
            .map(|request| request.phase.as_deref().unwrap())
            .collect();
        assert_eq!(stages.len(), expected_stages, "{workflow}");
        for request in requests.iter() {
            assert_strict_output(request.schema.as_ref().unwrap());
        }
    }
}

#[tokio::test]
async fn builtin_workflows_normalize_windows_and_dot_slash_agent_paths() {
    use serde_json::json;
    let fixture = tempfile::tempdir().unwrap();
    let (hunt, _) = run_catalog("bug-hunt", json!({"paths":["src"]}), fixture.path(), None).await;
    assert_eq!(hunt.result["findings"][0]["file"], "src/parse.rs");
    let (research, backend) = run_catalog(
        "deep-research",
        json!({"question":"Where?","areas":["src",r".\src\"]}),
        fixture.path(),
        None,
    )
    .await;
    assert_eq!(
        research.result["citations"][0]["reference"],
        "src/parse.rs:7"
    );
    assert_eq!(backend.requests.lock().unwrap().len(), 2);
    let (coverage, _) = run_catalog(
        "test-coverage",
        json!({"paths":["src"]}),
        fixture.path(),
        None,
    )
    .await;
    assert_eq!(coverage.result["gaps"][0]["file"], "src/parse.rs");
    assert_eq!(coverage.result["gaps"][0]["testPath"], "tests/parser.rs");
    let (refactor, _) = run_catalog("refactor-worktrees",json!({"goal":"Simplify","groups":[{"name":"a","paths":["src"]},{"name":"b","paths":["src"]}]}),fixture.path(),None).await;
    assert_eq!(refactor.result["conflicts"][0]["file"], "src/shared.rs");
}

#[tokio::test]
async fn builtin_glob_discovery_rejects_commas_in_literal_paths() {
    use serde_json::json;
    let fixture = tempfile::tempdir().unwrap();
    for (name, args) in [
        ("bug-hunt", json!({"paths":["src,other"]})),
        ("test-coverage", json!({"paths":["src,other"]})),
        (
            "deep-research",
            json!({"areas":["src,other"],"question":"Where?"}),
        ),
    ] {
        let (out, backend) = run_catalog(name, args, fixture.path(), None).await;
        assert_eq!(out.result["status"], "incomplete");
        assert!(backend.requests.lock().unwrap().is_empty());
        assert_eq!(out.result["coverage"]["failures"][0]["scope"], "src,other");
    }
}

#[tokio::test]
async fn test_coverage_rejects_duplicate_test_path_before_spawning_worktrees() {
    let fixture = tempfile::tempdir().unwrap();
    let (out, backend) = run_catalog(
        "test-coverage",
        serde_json::json!({"paths":["src","other"]}),
        fixture.path(),
        None,
    )
    .await;
    assert_eq!(out.result["status"], "incomplete");
    assert!(
        out.result["coverage"]["failures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|failure| {
                failure["reason"] == "overlap" && failure["scope"] == "tests/parser.rs"
            })
    );
    assert!(
        backend
            .requests
            .lock()
            .unwrap()
            .iter()
            .all(|request| request.isolation.is_none())
    );
}

#[tokio::test]
async fn refactor_worktrees_accepts_paths_from_subdirectory_cwd() {
    let fixture = tempfile::tempdir().unwrap();
    let cwd = fixture.path().join("subdirectory");
    std::fs::create_dir(&cwd).unwrap();
    let (out, backend) = run_catalog(
        "refactor-worktrees",
        serde_json::json!({
            "goal":"Simplify","groups":[{"name":"work","paths":["src"]}]
        }),
        &cwd,
        None,
    )
    .await;
    assert_eq!(out.result["status"], "completed", "{}", out.result);
    let requests = backend.requests.lock().unwrap();
    let prompt: serde_json::Value = serde_json::from_str(&requests[0].prompt).unwrap();
    assert_eq!(
        prompt["group"]["paths"],
        serde_json::json!(["packages/core/src"])
    );
}

const CASES: &[(&str, wf_core::SandboxMode, &str)] = &[
    (
        "code-review",
        wf_core::SandboxMode::ReadOnly,
        r#"{"level":"low"}"#,
    ),
    (
        "bug-hunt",
        wf_core::SandboxMode::ReadOnly,
        r#"{"paths":["src"],"depth":"deep"}"#,
    ),
    (
        "refactor-worktrees",
        wf_core::SandboxMode::WorkspaceWrite,
        r#"{"goal":"Simplify parsing","groups":[{"name":"parser","paths":["src"]}]}"#,
    ),
    (
        "test-coverage",
        wf_core::SandboxMode::WorkspaceWrite,
        r#"{"paths":["src"],"framework":"cargo test"}"#,
    ),
    (
        "deep-research",
        wf_core::SandboxMode::ReadOnly,
        r#"{"question":"Where is parsing implemented?","areas":["src"]}"#,
    ),
    (
        "ultracode",
        wf_core::SandboxMode::WorkspaceWrite,
        r#"{"goal":"Audit parser","scope":["src"],"constraints":["stay local"],"acceptance":["tests pass"],"mode":"review"}"#,
    ),
];

#[test]
fn all_builtin_workflows_pass_parse_script_and_args_schema_validation() {
    let temp = tempfile::tempdir().unwrap();
    let workflows = wf_store::Workflows::new(temp.path().join("state"))
        .find(temp.path())
        .unwrap();
    assert_eq!(workflows.len(), CASES.len());
    for (name, sandbox, args) in CASES {
        let workflow = workflows
            .iter()
            .find(|workflow| workflow.name == *name)
            .unwrap();
        assert_eq!(workflow.scope, wf_store::Scope::Builtin);
        let parsed = wf_engine::parse_script(&workflow.source.read_text().unwrap()).unwrap();
        assert_eq!(parsed.meta.name, *name);
        assert_eq!(parsed.meta.sandbox, *sandbox);
        assert!(parsed.meta.args_schema.is_some());
        let args = serde_json::from_str(args).unwrap();
        parsed.meta.validate_args(&args).unwrap();
        assert!(
            parsed
                .meta
                .validate_args(&serde_json::json!({"unknown":true}))
                .is_err()
        );
    }
}

#[test]
fn embedded_builtin_workflows_match_repo_files() {
    let temp = tempfile::tempdir().unwrap();
    let workflows = wf_store::Workflows::new(temp.path().join("state"))
        .find(temp.path())
        .unwrap();
    let repository =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/workflows");
    for (name, _, _) in CASES {
        let (_, embedded) = codex_wf::embedded::BUILTIN_WORKFLOWS
            .iter()
            .find(|(key, _)| key == name)
            .unwrap();
        let builtin = workflows
            .iter()
            .find(|workflow| workflow.name == *name)
            .unwrap();
        let file = std::fs::read_to_string(repository.join(format!("{name}.js"))).unwrap();
        assert_eq!(embedded.replace("\r\n", "\n"), file.replace("\r\n", "\n"));
        // Git may check out source lines with CRLF on Windows.
        assert_eq!(
            builtin.source.read_text().unwrap().replace("\r\n", "\n"),
            file.replace("\r\n", "\n")
        );
    }
}

#[derive(Default)]
struct CatalogRepo {
    prefix: &'static str,
}

impl wf_engine::RepoProvider for CatalogRepo {
    fn read(&self, request: wf_engine::RepoRequest) -> wf_engine::RepoFuture<'_> {
        use serde_json::json;
        use wf_engine::RepoRequest;
        Box::pin(async move {
            match request {
                RepoRequest::GitStatus => {
                    Ok(json!({"prefix":self.prefix,"head":"fixture","dirty":false,"files":[]}))
                }
                RepoRequest::Glob { pattern, .. } => {
                    assert!(
                        pattern.contains("src") || pattern.contains("other") || pattern == "**/*",
                        "{pattern}"
                    );
                    if pattern.contains("other") {
                        Ok(json!(["other/parse.rs"]))
                    } else {
                        Ok(json!(["src/shared.rs", "src/parse.rs"]))
                    }
                }
                RepoRequest::GitDiff { .. } => Ok(
                    json!({"files":["src/parse.rs"],"stat":"","scopeKind":"working-tree","truncated":false}),
                ),
                RepoRequest::GitLog { .. } => Ok(json!([])),
                RepoRequest::Read {
                    path,
                    start_line,
                    end_line,
                    ..
                } => {
                    assert!(matches!(path.as_str(), "src/parse.rs" | "src/shared.rs"));
                    assert_eq!(start_line, Some(7));
                    assert_eq!(end_line, Some(7));
                    Ok(
                        json!({"path":path,"content":"fn parse() { /* fixture */ }\n","bytes":29,"totalLines":null,"truncated":false}),
                    )
                }
                _ => unreachable!("unexpected repo read: {request:?}"),
            }
        })
    }

    fn worktree_diff(&self, tree: wf_core::WorktreeInfo, _: usize) -> wf_engine::RepoFuture<'_> {
        Box::pin(async move {
            let is_test = tree.branch.ends_with("/generated");
            let file = if is_test {
                "tests/parser.rs".to_owned()
            } else if self.prefix.is_empty() {
                "src/shared.rs".to_owned()
            } else {
                format!("{}/src/shared.rs", self.prefix)
            };
            Ok(
                serde_json::json!({"target":"fixture","content":format!("diff --git a/{file} b/{file}\n@@ -7,1 +7,1 @@\n-before\n+after\n"),"stat":"1 file changed","bytes":60,"empty":false,"truncated":false,"files":[file]}),
            )
        })
    }
}

struct CatalogBackend {
    trees: std::path::PathBuf,
    requests: std::sync::Mutex<Vec<wf_core::AgentSpec>>,
    fail: Option<&'static str>,
    web: Option<serde_json::Value>,
}

impl wf_core::AgentBackend for CatalogBackend {
    fn run(
        &self,
        spec: wf_core::AgentSpec,
        _: tokio::sync::mpsc::Sender<wf_core::AgentEvent>,
        _: tokio_util::sync::CancellationToken,
    ) -> wf_core::BackendFuture<'_, wf_core::AgentOutcome> {
        use serde_json::{Value, json};
        use wf_core::{AgentOutcome, FailureKind, WorktreeInfo};
        Box::pin(async move {
            let prompt: Value = serde_json::from_str(&spec.prompt).unwrap();
            self.requests.lock().unwrap().push(spec.clone());
            let task = prompt["task"].as_str().unwrap();
            if self.fail == Some(task) {
                return AgentOutcome::Failed {
                    reason: "fixture timeout".into(),
                    retryable: false,
                    kind: FailureKind::Timeout,
                };
            }
            let mut worktree = None;
            let response = match task {
                "audit" => {
                    json!({"findings":[{"file":".\\src\\parse.rs","line":7,"summary":"Blank input fails","evidence":"Empty input reaches the parser invariant."}]})
                }
                "critique" => {
                    json!({"reviews":[{"finding":0,"refuted":false,"reason":"No empty-input guard"}]})
                }
                "explore" => {
                    json!({"citations":[{"file":".\\src\\parse.rs","line":7,"claim":"Parsing starts here."}]})
                }
                "web-research" => self.web.clone().unwrap_or_else(
                    || json!({"citations":[],"contradictions":[],"missingSources":[]}),
                ),
                "synthesize" => {
                    json!({"sections":[{"text":"The parser entry point is parse.","citations":[0]}]})
                }
                "edit" | "generate" => {
                    assert_eq!(spec.isolation, Some(wf_core::Isolation::Worktree));
                    let name = if task == "edit" {
                        prompt["group"]["name"].as_str().unwrap()
                    } else {
                        "generated"
                    };
                    let path = self.trees.join(name);
                    std::fs::create_dir_all(&path).unwrap();
                    std::fs::write(path.join("tracked-fixture.txt"), "preserve me").unwrap();
                    worktree = Some(WorktreeInfo {
                        path,
                        branch: format!("codex-wf/fixture/{name}"),
                        base_commit: Some("fixture".into()),
                        changed: true,
                        snapshot: None,
                    });
                    json!({"summary":"Prepared scoped changes","verified":true,"verification":"Fixture verification passed"})
                }
                "integrate" => {
                    assert_eq!(spec.sandbox, wf_core::SandboxMode::ReadOnly);
                    let patches = prompt["patches"].as_array().unwrap();
                    if patches.len() > 1 {
                        json!({"summary":"Both patches edit the same base hunk","conflicts":[{"file":".\\src\\shared.rs","reason":"Both patches edit the same base hunk."}]})
                    } else {
                        json!({"summary":"Patch is compatible","conflicts":[]})
                    }
                }
                "gaps" => {
                    let path = prompt["path"].as_str().unwrap();
                    json!({"gaps":[{"file":format!(".\\{path}\\parse.rs"),"line":7,"behavior":"Handle blank input","testPath":".\\tests\\parser.rs"}]})
                }
                "review" => {
                    json!({"findings":[{"file":"src/parse.rs","line":7,"symbol":null,"severity":"high","summary":"Fixture defect","category":"correctness","failureScenario":"Empty input fails"}]})
                }
                "verify" => json!({"refuted":false,"reason":"Fixture evidence"}),
                "verify-tests" => {
                    assert_eq!(spec.sandbox, wf_core::SandboxMode::ReadOnly);
                    json!({"accepted":true,"reason":"The generated assertion exercises blank input."})
                }
                _ => unreachable!("unexpected catalog task: {task}"),
            };
            AgentOutcome::Completed {
                text: response.to_string(),
                value: None,
                worktree,
            }
        })
    }
}

async fn run_catalog(
    name: &str,
    args: serde_json::Value,
    fixture: &std::path::Path,
    fail: Option<&'static str>,
) -> (wf_engine::RunOutput, std::sync::Arc<CatalogBackend>) {
    run_catalog_with_web(name, args, fixture, fail, None).await
}

async fn run_catalog_with_web(
    name: &str,
    args: serde_json::Value,
    fixture: &std::path::Path,
    fail: Option<&'static str>,
    web: Option<serde_json::Value>,
) -> (wf_engine::RunOutput, std::sync::Arc<CatalogBackend>) {
    use std::sync::Arc;
    use wf_engine::{RunInput, Scheduler, parse_script, run_workflow};
    let state = fixture.join("state");
    let workflow = wf_store::Workflows::new(state.clone())
        .find(fixture)
        .unwrap()
        .into_iter()
        .find(|workflow| workflow.name == name)
        .unwrap();
    let parsed = parse_script(&workflow.source.read_text().unwrap()).unwrap();
    let backend = Arc::new(CatalogBackend {
        trees: fixture.join("trees"),
        requests: std::sync::Mutex::new(vec![]),
        fail,
        web,
    });
    let limits = wf_core::Limits::default();
    let scheduler = Scheduler::new(backend.clone(), limits.clone(), None)
        .unwrap()
        .with_repo_provider(Arc::new(CatalogRepo {
            prefix: if fixture.ends_with("subdirectory") {
                "packages/core"
            } else {
                ""
            },
        }))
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
    assert_eq!(output.status, wf_core::RunStatus::Completed, "{output:?}");
    (output, backend)
}

#[tokio::test]
async fn bug_hunt_and_deep_research_run_end_to_end_with_fake_backend_and_repo() {
    use serde_json::json;
    let fixture = tempfile::tempdir().unwrap();
    let (hunt, backend) =
        run_catalog("bug-hunt", json!({"paths":["src"]}), fixture.path(), None).await;
    assert_eq!(hunt.result["status"], "findings");
    assert_eq!(
        hunt.result["findings"][0]["verification"]["reason"],
        "No empty-input guard"
    );
    let tasks: Vec<_> = backend
        .requests
        .lock()
        .unwrap()
        .iter()
        .map(|spec| {
            serde_json::from_str::<serde_json::Value>(&spec.prompt).unwrap()["task"].clone()
        })
        .collect();
    assert_eq!(tasks, ["audit", "critique"].map(serde_json::Value::from));
    let question = json!({"question":"Where is parsing implemented?","areas":["src"]});
    let (research, _) = run_catalog("deep-research", question.clone(), fixture.path(), None).await;
    assert_eq!(research.result["status"], "completed");
    assert_eq!(
        research.result["citations"][0]["reference"],
        "src/parse.rs:7"
    );
    assert_eq!(
        research.result["sections"][0]["citations"][0],
        "src/parse.rs:7"
    );
    let (partial, _) = run_catalog(
        "deep-research",
        question,
        fixture.path(),
        Some("synthesize"),
    )
    .await;
    assert_eq!(partial.result["status"], "incomplete");
    assert_eq!(
        partial.result["coverage"]["failures"][0]["reason"],
        "timeout"
    );
    assert_eq!(
        partial.result["citations"][0]["reference"],
        "src/parse.rs:7"
    );
}

#[tokio::test]
async fn refactor_worktrees_preserves_worktrees_and_reports_conflicts_explicitly() {
    use serde_json::json;
    let fixture = tempfile::tempdir().unwrap();
    let (output, backend) = run_catalog("refactor-worktrees", json!({
        "goal":"Simplify parser",
        "groups":[{"name":"parser","paths":["src"]},{"name":"shared","paths":["src/shared.rs"]}],
        "verifyCommand":"cargo test -p parser"
    }), fixture.path(), None).await;
    assert_eq!(output.result["status"], "incomplete");
    assert_eq!(output.result["conflicts"][0]["file"], "src/shared.rs");
    assert_eq!(output.result["worktrees"].as_array().unwrap().len(), 2);
    for name in ["parser", "shared"] {
        assert!(
            fixture
                .path()
                .join("trees")
                .join(name)
                .join("tracked-fixture.txt")
                .is_file()
        );
    }
    assert_eq!(
        backend.requests.lock().unwrap().last().unwrap().sandbox,
        wf_core::SandboxMode::ReadOnly
    );
}

fn ultracode_args(mode: &str) -> serde_json::Value {
    serde_json::json!({
        "goal":"Audit parser",
        "scope":["src"],
        "constraints":["stay local"],
        "acceptance":["tests pass"],
        "mode":mode
    })
}

fn ultracode_request(cwd: &std::path::Path, args: serde_json::Value) -> RunWorkflowRequest {
    RunWorkflowRequest {
        name: Some("ultracode".into()),
        args: Some(args),
        cwd: Some(cwd.into()),
        ..RunWorkflowRequest::default()
    }
}

#[test]
fn ultracode_review_narrows_sandbox_ceiling_in_preview_and_launch_without_default_budget() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("state");
    let cwd = temp.path().join("repo");
    std::fs::create_dir(&cwd).unwrap();
    let review =
        inspect_workflow(&root, ultracode_request(&cwd, ultracode_args("review"))).unwrap();
    assert!(
        review.preview.contains("Sandbox ceiling: ReadOnly"),
        "{}",
        review.preview
    );
    assert!(
        !review.preview.contains("WorkspaceWrite"),
        "{}",
        review.preview
    );
    let id = review.launch(|_| Ok(42)).unwrap();
    let dir = codex_wf::commands::select_run(&root, Some(&id)).unwrap();
    assert_eq!(
        codex_wf::runner::RunConfig::load(&dir).unwrap().budget,
        None
    );
    let meta: wf_engine::WorkflowMeta =
        codex_wf::runner::read_json(&dir.path().join("meta.json")).unwrap();
    assert_eq!(meta.sandbox, wf_core::SandboxMode::ReadOnly);
    assert!(
        codex_wf::commands::preview(&dir, false)
            .unwrap()
            .contains("Sandbox ceiling: ReadOnly")
    );

    let implement =
        inspect_workflow(&root, ultracode_request(&cwd, ultracode_args("implement"))).unwrap();
    assert!(
        implement
            .preview
            .contains("Sandbox ceiling: WorkspaceWrite"),
        "{}",
        implement.preview
    );
}

#[test]
fn ultracode_rejects_invalid_invocation_args_before_creating_any_run() {
    use serde_json::json;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("state");
    let cwd = temp.path().join("repo");
    std::fs::create_dir(&cwd).unwrap();
    let invalid = [
        json!({"goal":"Audit","scope":["src"],"constraints":[],"acceptance":["tests"],"mode":"review","budget":100}),
        json!({"goal":"Audit","scope":["src"],"constraints":[],"mode":"review"}),
        json!({"goal":"","scope":["src"],"constraints":[],"acceptance":["tests"],"mode":"review"}),
        json!({"goal":"Audit","scope":[],"constraints":[],"acceptance":["tests"],"mode":"review"}),
        json!({"goal":"Audit","scope":["../escape"],"constraints":[],"acceptance":["tests"],"mode":"review"}),
        json!({"goal":"Audit","scope":["/absolute"],"constraints":[],"acceptance":["tests"],"mode":"review"}),
        json!({"goal":"Audit","scope":["C:\\secret"],"constraints":[],"acceptance":["tests"],"mode":"review"}),
        json!({"goal":"Audit","scope":[3],"constraints":[],"acceptance":["tests"],"mode":"review"}),
        json!({"goal":"Audit","scope":["src"],"constraints":[],"acceptance":[],"mode":"review"}),
        json!({"goal":"Audit","scope":["src"],"constraints":[],"acceptance":["tests"],"mode":"plan"}),
        json!({"goal":"Audit","scope":["src"],"constraints":[],"acceptance":["tests"],"mode":"review","distribution":{"workers":0,"parallelism":1}}),
        json!({"goal":"Audit","scope":["src"],"constraints":[],"acceptance":["tests"],"mode":"review","distribution":{"workers":4,"parallelism":5}}),
        json!({"goal":"Audit","scope":["src"],"constraints":[],"acceptance":["tests"],"mode":"review","distribution":{"workers":17,"parallelism":17}}),
        json!({"goal":"Audit","scope":["src"],"constraints":[],"acceptance":["tests"],"mode":"review","distribution":{"workers":4}}),
        json!({"goal":"Audit","scope":["src"],"constraints":[],"acceptance":["tests"],"mode":"review","distribution":{"workers":4,"parallelism":2,"extra":true}}),
        json!({"goal":"Audit","scope":["src"],"constraints":[],"acceptance":["tests"],"mode":"review","distribution":{"workers":4.5,"parallelism":2}}),
        json!({"goal":"Audit","scope":["src"],"constraints":[],"acceptance":["tests"],"mode":"review","model":42}),
    ];
    for args in &invalid {
        let error = inspect_workflow(&root, ultracode_request(&cwd, args.clone()));
        assert!(error.is_err(), "{args}");
        assert_eq!(codex_wf::commands::list_runs(&root).unwrap().len(), 0);
    }
    let valid = inspect_workflow(
        &root,
        ultracode_request(
            &cwd,
            json!({"goal":"Audit","scope":["."],"constraints":[],"acceptance":["tests"],"mode":"review","distribution":{"workers":4,"parallelism":2},"model":"fixture-model"}),
        ),
    );
    assert!(valid.is_ok());
}

#[test]
fn ultracode_registered_builtin_dry_run_validates_without_launching() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("state");
    let cwd = temp.path().join("repo");
    std::fs::create_dir(&cwd).unwrap();
    let prepared = inspect_workflow(
        &root,
        RunWorkflowRequest {
            dry_run: true,
            ..ultracode_request(&cwd, ultracode_args("review"))
        },
    )
    .unwrap();
    let snapshot = prepared.dry_run();
    assert_eq!(snapshot["dryRun"].as_bool(), Some(true));
    assert!(
        snapshot["preview"]
            .as_str()
            .unwrap()
            .contains("Sandbox ceiling: ReadOnly")
    );
    assert_eq!(codex_wf::commands::list_runs(&root).unwrap().len(), 0);
}

#[tokio::test]
async fn test_coverage_generates_and_verifies_scoped_tests_in_isolation() {
    let fixture = tempfile::tempdir().unwrap();
    let (output, backend) = run_catalog(
        "test-coverage",
        serde_json::json!({"paths":["src"],"framework":"cargo test"}),
        fixture.path(),
        None,
    )
    .await;
    assert_eq!(output.result["status"], "completed");
    assert_eq!(
        output.result["worktrees"][0]["verification"]["accepted"],
        true
    );
    let requests = backend.requests.lock().unwrap();
    assert_eq!(
        requests.iter().map(|spec| spec.sandbox).collect::<Vec<_>>(),
        [
            wf_core::SandboxMode::ReadOnly,
            wf_core::SandboxMode::WorkspaceWrite,
            wf_core::SandboxMode::ReadOnly
        ]
    );
}

fn catalog_tasks(backend: &CatalogBackend) -> Vec<String> {
    backend
        .requests
        .lock()
        .unwrap()
        .iter()
        .map(|spec| {
            serde_json::from_str::<serde_json::Value>(&spec.prompt).unwrap()["task"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

#[tokio::test]
async fn deep_research_without_explicit_web_keeps_local_only_behavior() {
    let fixture = tempfile::tempdir().unwrap();
    let (out, backend) = run_catalog(
        "deep-research",
        serde_json::json!({"question":"Where?","areas":["src"]}),
        fixture.path(),
        None,
    )
    .await;
    assert_eq!(out.result["status"], "completed");
    assert_eq!(
        catalog_tasks(&backend),
        vec!["explore".to_owned(), "synthesize".to_owned()]
    );
    assert!(out.result.get("externalCitations").is_none());
}

#[tokio::test]
async fn deep_research_explicit_web_separates_external_citations_via_capable_agent() {
    let fixture = tempfile::tempdir().unwrap();
    let (out, backend) = run_catalog_with_web(
        "deep-research",
        serde_json::json!({"question":"Where?","areas":["src"],"web":true}),
        fixture.path(),
        None,
        Some(serde_json::json!({
            "citations":[{
                "url":"https://example.invalid/parser-spec",
                "date":"2026-01-02",
                "evidence":"The published parser specification names parse as the entry point.",
                "claim":"parse is the documented parser entry point"
            }],
            "contradictions":[],
            "missingSources":[]
        })),
    )
    .await;
    assert_eq!(out.result["status"], "completed");
    assert_eq!(out.result["citations"][0]["reference"], "src/parse.rs:7");
    assert_eq!(
        out.result["externalCitations"][0]["url"],
        "https://example.invalid/parser-spec"
    );
    assert_eq!(out.result["externalCitations"][0]["date"], "2026-01-02");
    assert_eq!(
        out.result["externalCitations"][0]["claim"],
        "parse is the documented parser entry point"
    );
    assert!(
        out.result["externalCitations"][0]["evidence"]
            .as_str()
            .unwrap()
            .contains("specification")
    );
    assert_eq!(out.result["contradictions"], serde_json::json!([]));
    assert_eq!(out.result["missingSources"], serde_json::json!([]));
    assert_eq!(
        catalog_tasks(&backend),
        vec![
            "explore".to_owned(),
            "web-research".to_owned(),
            "synthesize".to_owned()
        ]
    );
    let requests = backend.requests.lock().unwrap();
    let web = requests
        .iter()
        .find(|spec| spec.prompt.contains("\"web-research\""))
        .unwrap();
    assert_eq!(web.sandbox, wf_core::SandboxMode::ReadOnly);
    assert_eq!(web.agent_type.as_deref(), Some("general-purpose"));
    assert!(web.isolation.is_none());
    assert_strict_output(web.schema.as_ref().unwrap());
    assert!(web.prompt.contains("web"));
}

#[tokio::test]
async fn deep_research_web_contradictions_and_missing_sources_keep_partial_report() {
    let fixture = tempfile::tempdir().unwrap();
    let (out, _) = run_catalog_with_web(
        "deep-research",
        serde_json::json!({"question":"Where?","areas":["src"],"web":true}),
        fixture.path(),
        None,
        Some(serde_json::json!({
            "citations":[{
                "url":"https://example.invalid/entry",
                "date":"2026-02-03",
                "evidence":"One page describes a different entry point.",
                "claim":"Module start differs"
            }],
            "contradictions":[{
                "topic":"Parser entry point",
                "sources":["https://example.invalid/entry","https://example.invalid/parser-spec"],
                "detail":"Two external pages disagree about the exported entry point."
            }],
            "missingSources":[{
                "url":"https://example.invalid/offline",
                "reason":"Connection refused while the host is offline."
            }]
        })),
    )
    .await;
    assert_eq!(out.result["status"], "incomplete");
    assert_eq!(out.result["citations"][0]["reference"], "src/parse.rs:7");
    assert_eq!(
        out.result["contradictions"][0]["topic"],
        "Parser entry point"
    );
    assert_eq!(
        out.result["missingSources"][0]["url"],
        "https://example.invalid/offline"
    );
    assert!(
        out.result["coverage"]["failures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|failure| {
                failure["reason"] == "source"
                    && failure["scope"] == "https://example.invalid/offline"
            })
    );
}

#[tokio::test]
async fn deep_research_web_agent_failure_preserves_verified_local_evidence() {
    let fixture = tempfile::tempdir().unwrap();
    let (out, _) = run_catalog_with_web(
        "deep-research",
        serde_json::json!({"question":"Where?","areas":["src"],"web":true}),
        fixture.path(),
        Some("web-research"),
        None,
    )
    .await;
    assert_eq!(out.result["status"], "incomplete");
    assert_eq!(out.result["citations"][0]["reference"], "src/parse.rs:7");
    assert_eq!(out.result["externalCitations"], serde_json::json!([]));
    assert_eq!(out.result["missingSources"], serde_json::json!([]));
    assert!(
        out.result["coverage"]["failures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|failure| failure["stage"] == "Web")
    );
}

#[test]
fn deep_research_args_schema_requires_boolean_web_flag() {
    let temp = tempfile::tempdir().unwrap();
    let workflows = wf_store::Workflows::new(temp.path().join("state"))
        .find(temp.path())
        .unwrap();
    let workflow = workflows
        .iter()
        .find(|workflow| workflow.name == "deep-research")
        .unwrap();
    let parsed = wf_engine::parse_script(&workflow.source.read_text().unwrap()).unwrap();
    parsed
        .meta
        .validate_args(&serde_json::json!({"question":"Where?","web":true}))
        .unwrap();
    assert!(
        parsed
            .meta
            .validate_args(&serde_json::json!({"question":"Where?","web":"yes"}))
            .is_err()
    );
}
