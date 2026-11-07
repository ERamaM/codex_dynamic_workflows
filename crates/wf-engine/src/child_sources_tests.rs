use crate::{StoredWorkflows, WorkflowRef, WorkflowSource};
use std::fs;

fn source(body: &str) -> String {
    format!("export const meta={{name:'child',description:'test'}};{body}")
}

#[test]
fn resume_ignores_edited_child_file() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("repo");
    let dir = cwd.join(".codex-wf/workflows");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("child.js");
    fs::write(&path, source("return 'FIRST';")).unwrap();
    let run = temp.path().join("run");
    let loader = StoredWorkflows::new(temp.path().join("state"), cwd.clone()).with_run(run.clone());
    let first = loader.load(&WorkflowRef::Name("child".into())).unwrap();
    assert!(
        run.join("workflows")
            .join(format!("{}.js", first.digest))
            .is_file()
    );
    fs::write(&path, source("return 'SECOND';")).unwrap();
    let loader = StoredWorkflows::new(temp.path().join("state"), cwd).with_run(run);
    let resumed = loader.load(&WorkflowRef::Name("child".into())).unwrap();
    assert_eq!(resumed.digest, first.digest);
    assert!(resumed.parsed.body.contains("FIRST"));
}

#[test]
fn script_path_outside_cwd_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("repo");
    fs::create_dir(&cwd).unwrap();
    fs::write(temp.path().join("outside.js"), source("return 4;")).unwrap();
    let loader = StoredWorkflows::new(temp.path().join("state"), cwd);
    assert!(
        loader
            .load(&WorkflowRef::Path("../outside.js".into()))
            .is_err()
    );
}

#[test]
fn script_path_inside_cwd_loads_and_preview_does_not_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("child.js"), source("return 4;")).unwrap();
    let loader = StoredWorkflows::new(temp.path().join("state"), temp.path().into());
    assert_eq!(
        loader
            .load(&WorkflowRef::Path("child.js".into()))
            .unwrap()
            .parsed
            .meta
            .name,
        "child"
    );
    assert!(!temp.path().join("workflows").exists());
}

#[cfg(unix)]
#[test]
fn linked_script_path_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("child.js"), source("return 4;")).unwrap();
    std::os::unix::fs::symlink(temp.path().join("child.js"), temp.path().join("linked.js"))
        .unwrap();
    assert!(
        StoredWorkflows::new(temp.path().join("state"), temp.path().into())
            .load(&WorkflowRef::Path("linked.js".into()))
            .is_err()
    );
}
