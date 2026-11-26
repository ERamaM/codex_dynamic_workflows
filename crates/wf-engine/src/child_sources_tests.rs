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

#[test]
fn relative_child_path_spellings_reuse_same_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("child.js");
    let run = temp.path().join("run");
    let loader = || {
        StoredWorkflows::new(temp.path().join("state"), temp.path().into()).with_run(run.clone())
    };
    fs::write(&path, source("return 'first';")).unwrap();
    let original = loader()
        .load(&WorkflowRef::Path("child.js".into()))
        .unwrap();
    fs::write(&path, source("return 'second';")).unwrap();
    let resumed = loader()
        .load(&WorkflowRef::Path("./child.js".into()))
        .unwrap();
    assert_eq!(resumed.digest, original.digest);
}

#[test]
fn mixed_case_and_relative_child_refs_enforce_source_identity() {
    use wf_core::SourceIdentity;
    let temp = tempfile::tempdir().unwrap();
    let named = temp.path().join(".codex-wf/workflows");
    fs::create_dir_all(&named).unwrap();
    let path = named.join("Child.js");
    fs::write(&path, source("return 'approved';")).unwrap();
    let loader = || StoredWorkflows::new(temp.path().join("state"), temp.path().into());
    let spellings = [
        (
            WorkflowRef::Name("CHILD".into()),
            WorkflowRef::Name("child".into()),
        ),
        (
            WorkflowRef::Path("./.codex-wf/workflows/Child.js".into()),
            WorkflowRef::Path(".codex-wf/workflows/Child.js".into()),
        ),
    ];
    let expected = spellings
        .iter()
        .map(|(previewed, _)| {
            let approved = loader().load(previewed).unwrap();
            (
                previewed.clone(),
                SourceIdentity::Resolved {
                    origin: approved.source,
                    digest: approved.digest,
                },
            )
        })
        .collect::<Vec<_>>();
    fs::write(path, source("return 'edited';")).unwrap();
    let checked = loader().with_expectations(expected);
    for (_, resolved) in spellings {
        assert!(
            checked
                .load(&resolved)
                .unwrap_err()
                .contains("static reference changed")
        );
    }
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
