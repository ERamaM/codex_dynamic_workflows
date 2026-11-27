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
