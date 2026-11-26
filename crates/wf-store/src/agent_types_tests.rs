use crate::AgentTypes;
use std::{fs, path::Path};
use wf_core::AgentTypeRegistry;

const BUILTINS: &[(&str, &str)] = &[(
    "explore",
    "description='builtin'\ninstructions='Explore'\nsandbox='read-only'\n",
)];
fn write(dir: &Path, name: &str, body: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join(format!("{name}.toml")), body).unwrap();
}
fn definition(description: &str) -> String {
    format!("description='{description}'\ninstructions='Read files'\n")
}

#[test]
fn project_agent_type_overrides_personal_and_builtin() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("state");
    let cwd = temp.path().join("repo");
    fs::create_dir_all(cwd.join(".git")).unwrap();
    write(&root.join("agents"), "explore", &definition("personal"));
    let registry = AgentTypes::new(root.clone(), cwd.clone(), BUILTINS);
    assert_eq!(registry.resolve("explore").unwrap().description, "personal");
    write(
        &cwd.join(".codex-wf/agents"),
        "explore",
        &definition("project"),
    );
    let def = AgentTypes::new(root, cwd, BUILTINS)
        .resolve("explore")
        .unwrap();
    assert_eq!(def.description, "project");
    assert!(def.source.contains("project"));
}

#[test]
fn closest_project_directory_wins() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("sub");
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir(temp.path().join(".git")).unwrap();
    write(
        &temp.path().join(".codex-wf/agents"),
        "explore",
        &definition("outer"),
    );
    write(
        &cwd.join(".codex-wf/agents"),
        "explore",
        &definition("inner"),
    );
    assert_eq!(
        AgentTypes::new(temp.path().join("state"), cwd, BUILTINS)
            .resolve("explore")
            .unwrap()
            .description,
        "inner"
    );
}

#[test]
fn agent_type_lookup_is_case_insensitive() {
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join(".codex-wf/agents"),
        "EXPLORE",
        &definition("project"),
    );
    assert_eq!(
        AgentTypes::new(temp.path().join("state"), temp.path().into(), BUILTINS)
            .resolve("ExPlOrE")
            .unwrap()
            .name,
        "explore"
    );
}

#[test]
fn unknown_field_in_definition_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join(".codex-wf/agents"),
        "bad",
        &(definition("bad") + "tools=['shell']\n"),
    );
    let error = AgentTypes::new(temp.path().join("state"), temp.path().into(), BUILTINS)
        .resolve("bad")
        .unwrap_err();
    assert!(error.contains("tools"));
}

#[test]
fn path_traversal_name_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let registry = AgentTypes::new(temp.path().join("state"), temp.path().into(), BUILTINS);
    for name in ["../explore", "a/b", "a\\b", "CON", ""] {
        assert!(registry.resolve(name).is_err());
    }
}

#[test]
fn no_path_uses_forbidden_sandbox() {
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join(".codex-wf/agents"),
        "bad",
        &(definition("bad") + "sandbox='danger-full-access'\n"),
    );
    assert!(
        AgentTypes::new(temp.path().join("state"), temp.path().into(), BUILTINS)
            .resolve("bad")
            .is_err()
    );
}

#[test]
fn resume_uses_snapshot_after_definition_edit() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(".codex-wf/agents");
    let run = temp.path().join("run");
    write(&path, "explore", &definition("first"));
    let registry = AgentTypes::new(temp.path().join("state"), temp.path().into(), BUILTINS)
        .with_run(run.clone());
    let first = registry.resolve("explore").unwrap();
    write(&path, "explore", &definition("second"));
    assert_eq!(registry.resolve("explore").unwrap(), first);
    let resumed =
        AgentTypes::new(temp.path().join("state"), temp.path().into(), BUILTINS).with_run(run);
    assert_eq!(resumed.resolve("explore").unwrap(), first);
}

#[test]
fn orphaned_agent_type_origin_does_not_brick_resume() {
    let temp = tempfile::tempdir().unwrap();
    let run = temp.path().join("run");
    let snapshots = run.join("agent-types");
    fs::create_dir_all(&snapshots).unwrap();
    fs::write(snapshots.join("explore.origin"), "interrupted snapshot").unwrap();
    let lookup = || {
        AgentTypes::new(temp.path().join("state"), temp.path().into(), BUILTINS)
            .with_run(run.clone())
    };
    let first = lookup().resolve("explore").unwrap();
    assert_eq!(first.source, "builtin");
    assert_eq!(lookup().resolve("explore").unwrap(), first);
}

#[test]
fn oversized_definition_is_rejected_before_parsing() {
    let temp = tempfile::tempdir().unwrap();
    write(
        &temp.path().join(".codex-wf/agents"),
        "large",
        &" ".repeat(256 * 1024 + 1),
    );
    assert!(
        AgentTypes::new(temp.path().join("state"), temp.path().into(), BUILTINS)
            .resolve("large")
            .unwrap_err()
            .contains("256 KiB")
    );
}

#[test]
fn preview_resolves_without_creating_snapshots() {
    let temp = tempfile::tempdir().unwrap();
    let run = temp.path().join("run");
    let registry = AgentTypes::new(temp.path().join("state"), temp.path().into(), BUILTINS)
        .preview_snapshots(run.clone());
    assert!(registry.resolve("explore").is_ok());
    assert!(!run.exists());
}

#[test]
fn discovery_does_not_cross_git_root() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().join("repo");
    fs::create_dir_all(cwd.join(".git")).unwrap();
    write(
        &temp.path().join(".codex-wf/agents"),
        "outside",
        &definition("outside"),
    );
    assert!(
        AgentTypes::new(temp.path().join("state"), cwd, BUILTINS)
            .resolve("outside")
            .is_err()
    );
}

#[cfg(unix)]
#[test]
fn linked_definition_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".codex-wf/agents");
    fs::create_dir_all(&dir).unwrap();
    let outside = temp.path().join("outside.toml");
    fs::write(&outside, definition("outside")).unwrap();
    std::os::unix::fs::symlink(outside, dir.join("explore.toml")).unwrap();
    assert!(
        AgentTypes::new(temp.path().join("state"), temp.path().into(), BUILTINS)
            .resolve("explore")
            .is_err()
    );
}
