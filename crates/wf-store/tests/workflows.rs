#![allow(clippy::unwrap_used)] // Temporary filesystem fixtures and assertions only.
use std::fs;
use wf_store::{RunDir, Scope, Workflows};

fn project() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join(".git")).unwrap();
    root
}
fn saved(cwd: &std::path::Path, name: &str, text: &str) {
    let dir = cwd.join(".codex-wf/workflows");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{name}.js")), text).unwrap();
}
fn run(root: &std::path::Path, name: &str) -> RunDir {
    let run = RunDir::create(root, "save").unwrap();
    fs::write(
        run.path().join("meta.json"),
        serde_json::to_vec(&serde_json::json!({"name":name})).unwrap(),
    )
    .unwrap();
    fs::write(run.script_path(), "return args;").unwrap();
    run
}
#[test]
fn project_workflow_overrides_personal() {
    let root = project();
    let personal = tempfile::tempdir().unwrap();
    fs::create_dir(personal.path().join("workflows")).unwrap();
    fs::write(personal.path().join("workflows/audit.js"), "personal").unwrap();
    saved(root.path(), "audit", "project");
    let workflows = Workflows::new(personal.path().into());
    let found = workflows.find(root.path()).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(fs::read_to_string(&found[0].path).unwrap(), "project");
}
#[test]
fn closest_project_directory_wins() {
    let root = project();
    let personal = tempfile::tempdir().unwrap();
    let child = root.path().join("packages/one");
    fs::create_dir_all(&child).unwrap();
    saved(root.path(), "audit", "root");
    saved(&child, "audit", "closest");
    let found = Workflows::new(personal.path().into()).find(&child).unwrap();
    assert_eq!(fs::read_to_string(&found[0].path).unwrap(), "closest");
}
#[test]
fn save_rejects_path_traversal_in_name() {
    for name in [
        "../escape",
        "x\\escape",
        "..",
        "x:stream",
        "CON",
        "a..b",
        "trailing.",
    ] {
        let root = project();
        let personal = tempfile::tempdir().unwrap();
        let run = run(root.path(), name);
        assert!(
            Workflows::new(personal.path().into())
                .save(&run, Scope::Project, root.path())
                .is_err(),
            "{name}"
        );
        assert!(!root.path().join(".codex-wf").exists());
    }
}
#[test]
fn save_never_overwrites_existing_workflow() {
    let root = project();
    let personal = tempfile::tempdir().unwrap();
    let run = run(root.path(), "audit");
    let workflows = Workflows::new(personal.path().into());
    let path = workflows.save(&run, Scope::Project, root.path()).unwrap();
    assert!(workflows.save(&run, Scope::Project, root.path()).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "return args;");
    assert!(
        workflows
            .save(&run, Scope::Personal, root.path())
            .unwrap()
            .starts_with(personal.path())
    );
}
#[test]
fn cleanup_claim_prevents_new_runner_lease() {
    let root = tempfile::tempdir().unwrap();
    let dir = run(root.path(), "audit");
    fs::write(dir.path().join(".cleaning"), "").unwrap();
    assert!(wf_store::RunLock::acquire(&dir).is_err());
}
#[cfg(unix)]
#[test]
fn save_refuses_symlink_target() {
    let root = project();
    let outside = tempfile::tempdir().unwrap();
    let run = run(root.path(), "audit");
    std::os::unix::fs::symlink(outside.path(), root.path().join(".codex-wf")).unwrap();
    assert!(
        Workflows::new(outside.path().into())
            .save(&run, Scope::Project, root.path())
            .is_err()
    );
    assert!(!outside.path().join("workflows").exists());
}
