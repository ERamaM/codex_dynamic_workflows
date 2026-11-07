#![allow(clippy::unwrap_used)] // Temporary selection fixtures and parser assertions only.
use clap::Parser;
use codex_wf::{
    cli::Cli,
    mcp::{PrepareRequest, WorkflowService},
};
fn prepare(root: &std::path::Path, cwd: &std::path::Path) -> codex_wf::mcp::PreparedWorkflow {
    WorkflowService::new(root.into())
        .prepare(PrepareRequest {
            script: None,
            script_path: None,
            name: Some("code-review".into()),
            args: Some(serde_json::json!({"level":"low"})),
            cwd: Some(cwd.into()),
            budget: None,
            resume_from: None,
            force: false,
        })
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
fn project_code_review_overrides_builtin_and_preview_shows_origin() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("state");
    let cwd = temp.path().join("repo");
    std::fs::create_dir(&cwd).unwrap();
    let builtin = prepare(&root, &cwd);
    assert!(builtin.preview.contains("Origen: incluido"));
    let saved = cwd.join(".codex-wf/workflows");
    std::fs::create_dir_all(&saved).unwrap();
    std::fs::write(saved.join("code-review.js"),"export const meta={name:'project-review',description:'Project override',sandbox:'workspace-write'};return 4;").unwrap();
    let project = prepare(&root, &cwd);
    assert!(project.preview.contains("Origen: proyecto:"));
    assert!(project.preview.contains("WorkspaceWrite"));
    assert!(
        project
            .preview
            .contains("WARNING: reemplaza al workflow incluido code-review")
    );
}
#[test]
fn embedded_code_review_matches_repo_file() {
    assert_eq!(
        codex_wf::embedded::CODE_REVIEW_WORKFLOW,
        include_str!("../../../assets/workflows/code-review.js")
    );
}
