#![allow(clippy::unwrap_used, clippy::expect_used)] // Tests only.
use std::{path::Path, process::Command};
use wf_codex::Worktree;

fn repo() -> tempfile::TempDir {
    let root = tempfile::Builder::new()
        .prefix("git café ")
        .tempdir()
        .unwrap();
    git(root.path(), &["init", "--initial-branch=main"]);
    // Never run host-global hooks for commits in this temporary fixture.
    git(root.path(), &["config", "core.hooksPath", ".git/hooks"]);
    git(root.path(), &["config", "user.name", "WF Test"]);
    git(root.path(), &["config", "user.email", "wf@example.invalid"]);
    std::fs::write(root.path().join("file.txt"), "initial").unwrap();
    git(root.path(), &["add", "file.txt"]);
    git(root.path(), &["commit", "-m", "initial"]);
    root
}
fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn worktree_outside_git_repo_fails_with_clear_reason() {
    let root = tempfile::tempdir().unwrap();
    assert!(
        Worktree::create(root.path(), &root.path().join("tree"))
            .unwrap_err()
            .contains("Git repository")
    );
}

#[test]
fn ignored_deliverables_survive_cleanup_and_invalidate_reuse_when_edited() {
    let root = repo();
    std::fs::write(root.path().join(".gitignore"), "deliverable/\n").unwrap();
    git(root.path(), &["add", ".gitignore"]);
    git(
        root.path(),
        &["commit", "-m", "ignore generated deliverables"],
    );
    let path = root.path().join("tree");
    let worktree = Worktree::create(root.path(), &path).unwrap();
    std::fs::create_dir(path.join("deliverable")).unwrap();
    let output = path.join("deliverable/result.txt");
    std::fs::write(&output, "valuable output").unwrap();
    let result = worktree.finish().unwrap();
    assert!(result.changed, "ignored data must prevent worktree removal");
    assert_eq!(std::fs::read_to_string(&output).unwrap(), "valuable output");
    assert!(Worktree::unchanged(&result));
    std::fs::write(&output, "edited output").unwrap();
    assert!(!Worktree::unchanged(&result));
}

#[test]
fn worktree_creation_does_not_execute_repository_hooks() {
    let root = repo();
    let hooks = root.path().join(".githooks");
    std::fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("post-checkout");
    std::fs::write(&hook, b"#!/bin/sh\nprintf hook-ran > hook-marker.txt\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    git(root.path(), &["add", ".githooks"]);
    git(root.path(), &["commit", "-m", "tracked harmless hook"]);
    git(root.path(), &["config", "core.hooksPath", ".githooks"]);
    let path = root.path().join("tree");
    let worktree = Worktree::create(root.path(), &path).unwrap();
    assert!(
        !path.join("hook-marker.txt").exists(),
        "host hook executed before the agent sandbox"
    );
    worktree.finish().unwrap();
}

#[test]
fn unchanged_worktree_is_removed() {
    let root = repo();
    let path = root.path().join("tree");
    let result = Worktree::create(root.path(), &path)
        .unwrap()
        .finish()
        .unwrap();
    assert!(!result.changed);
    assert!(!path.exists());
}

#[test]
fn clean_removed_worktree_supports_consistent_reuse_semantics() {
    let root = repo();
    let path = root.path().join("tree");
    let result = Worktree::create(root.path(), &path)
        .unwrap()
        .finish()
        .unwrap();
    assert!(!result.changed);
    assert!(Worktree::unchanged_in(&result, root.path()));
    git(root.path(), &["commit", "--allow-empty", "-m", "new HEAD"]);
    assert!(!Worktree::unchanged_in(&result, root.path()));
}

#[test]
fn worktree_preserves_nested_git_dir_and_accepts_canonical_parent() {
    let root = repo();
    let base = root.path().canonicalize().unwrap();
    let path = base.join("tree");
    let tree = Worktree::create(&base, &path).unwrap();
    let nested = path.join("nested");
    std::fs::create_dir(&nested).unwrap();
    git(&nested, &["init", "--initial-branch=main"]);
    let result = tree.finish().unwrap();
    assert!(result.changed);
    assert!(nested.join(".git").is_dir());
    assert_eq!(result.snapshot, None);
}

#[test]
fn worktree_inspection_refuses_a_different_linked_repository() {
    let root = repo();
    let path = root.path().join("tree");
    let other_path = root.path().join("other");
    let worktree = Worktree::create(root.path(), &path).unwrap();
    let other = Worktree::create(root.path(), &other_path).unwrap();
    let deliverable = path.join("result.txt");
    std::fs::write(&deliverable, "keep this file").unwrap();
    std::fs::copy(other_path.join(".git"), path.join(".git")).unwrap();
    let error = worktree.finish().unwrap_err();
    assert!(error.contains("Git metadata changed"), "{error}");
    assert_eq!(
        std::fs::read_to_string(deliverable).unwrap(),
        "keep this file"
    );
    other.finish().unwrap();
}

#[test]
fn changed_worktree_is_kept_and_reuse_detects_content_and_head_changes() {
    let root = repo();
    let path = root.path().join("tree");
    let worktree = Worktree::create(root.path(), &path).unwrap();
    std::fs::write(path.join("file.txt"), "agent change").unwrap();
    std::fs::write(path.join("new.txt"), "untracked").unwrap();
    let result = worktree.finish().unwrap();
    assert!(result.changed);
    assert!(Worktree::unchanged(&result));
    std::fs::write(path.join("file.txt"), "user edit same status").unwrap();
    assert!(!Worktree::unchanged(&result));
    std::fs::write(path.join("file.txt"), "agent change").unwrap();
    assert!(Worktree::unchanged(&result));
    git(&path, &["add", "."]);
    git(&path, &["commit", "-m", "agent commit"]);
    assert!(!Worktree::unchanged(&result));
    // A clean tree with commits must also survive cleanup, to preserve work.
    let second = Worktree::create(root.path(), &root.path().join("second")).unwrap();
    std::fs::write(second.path().join("file.txt"), "committed").unwrap();
    git(second.path(), &["add", "."]);
    git(second.path(), &["commit", "-m", "committed work"]);
    let committed = second.finish().unwrap();
    assert!(committed.changed && committed.path.exists());
}

#[test]
fn worktree_creates_named_branch_and_removes_branch_when_unchanged() {
    let fixture = repo();
    let root = fixture.path();
    let tree = Worktree::create(root, &root.join("tree")).unwrap();
    let result = tree.finish().unwrap();
    assert!(result.branch.starts_with("codex-wf/"), "{}", result.branch);
    assert!(!result.changed);
    assert!(!result.path.exists());
    let reference = format!("refs/heads/{}", result.branch);
    let output = Command::new("git")
        .current_dir(root)
        .args(["show-ref", "--verify", "--quiet", &reference])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
}
