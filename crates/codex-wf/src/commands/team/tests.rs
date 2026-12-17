#![allow(clippy::unwrap_used, clippy::too_many_lines)] // Offline M17 staging fixtures and assertions.
use super::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use wf_core::{AgentOutcome, WorktreeInfo};
use wf_store::{Journal, JournalEntry, RunDir};

use crate::commands::team_fixture::{
    BuiltTeam, MemberSpec, MessageSpec, TaskSpec, append_snapshot, build_team, encode_mutated,
};

const SECRET_BODY: &str = "secret inbox body must stay private";

fn commit_all(repo: &git2::Repository, message: &str) -> git2::Oid {
    let mut index = repo.index().unwrap();
    index
        .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
        .unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
    let parent = repo
        .head()
        .ok()
        .and_then(|head| head.target())
        .and_then(|oid| repo.find_commit(oid).ok());
    let parent_refs: Vec<&git2::Commit<'_>> = parent.iter().collect();
    repo.commit(
        Some("HEAD"),
        &signature,
        &signature,
        message,
        &tree,
        &parent_refs,
    )
    .unwrap()
}

fn repo_fixture(root: &Path) -> (git2::Repository, git2::Oid) {
    let repo_path = root.join("repo");
    std::fs::create_dir(&repo_path).unwrap();
    let repo = git2::Repository::init(&repo_path).unwrap();
    std::fs::write(repo_path.join("a.txt"), "base a\n").unwrap();
    std::fs::write(repo_path.join("b.txt"), "base b\n").unwrap();
    std::fs::write(repo_path.join("shared.txt"), "base shared\n").unwrap();
    let base = commit_all(&repo, "base");
    (repo, base)
}

fn run_fixture(root: &Path, repo_path: &Path) -> (RunDir, String) {
    let config = crate::runner::RunConfig::new(repo_path.to_path_buf(), json!(null), None);
    let dir = crate::commands::prepare_run(
        &root.join("state"),
        "export const meta={name:'m17-stage',description:'fixture'};return 1;",
        &config,
    )
    .unwrap();
    crate::runner::RunnerState {
        status: "completed".into(),
        pid: None,
        paused: false,
        endpoint: None,
        updated_at: None,
    }
    .save(&dir)
    .unwrap();
    let id = crate::commands::run_id(&dir).unwrap();
    (dir, id)
}

fn linked_worktree(
    repo: &git2::Repository,
    dir: &RunDir,
    id: &str,
    task: &str,
    base: git2::Oid,
    edits: &[(&str, &str)],
) -> WorktreeInfo {
    let branch = format!("codex-wf/{id}/{task}");
    let reference = repo
        .reference(&format!("refs/heads/{branch}"), base, false, "fixture")
        .unwrap();
    let root = dir.path().join("worktrees");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join(format!("tree-{task}"));
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(&reference));
    let _worktree = repo
        .worktree(&format!("tree-{task}"), &path, Some(&options))
        .unwrap();
    for &(name, content) in edits {
        let target = path.join(name);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(target, content).unwrap();
    }
    WorktreeInfo {
        base_commit: Some(base.to_string()),
        path,
        branch,
        changed: true,
        snapshot: None,
    }
}

fn append_finished(dir: &RunDir, seq: u64, agent_id: &str, tree: WorktreeInfo) {
    let mut journal = Journal::open(dir.journal_path()).unwrap();
    journal
        .append(&JournalEntry::AgentFinished {
            seq,
            agent_id: agent_id.into(),
            outcome: AgentOutcome::Completed {
                text: "done".into(),
                value: None,
                worktree: Some(tree),
            },
            tokens: 0,
            usage: None,
        })
        .unwrap();
}

#[allow(clippy::needless_pass_by_value)] // Tests supply temporary task lists.
fn board_fixture(tasks: Vec<TaskSpec>) -> BuiltTeam {
    build_team(
        &[
            MemberSpec::new("m1", "worker"),
            MemberSpec::new("m2", "worker"),
        ],
        &tasks,
        &[MessageSpec::new("m1", "m2", SECRET_BODY, "secret-1")],
    )
    .unwrap()
}

fn manifests(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![root.join("state/runs")];
    while let Some(path) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.file_name().is_some_and(|name| name == "manifest.json") {
                found.push(path);
            }
        }
    }
    found
}

#[test]
fn sanitize_board_bounds_and_redacts_plan_history_and_private_data() {
    let hash = "a".repeat(64);
    let entries: Vec<Value> = (0..10)
        .map(|index| {
            json!({
                "revision": index + 1,
                "inputHash": hash,
                "plan": {
                    "goal": "PRIVATE_GOAL_CANARY",
                    "tasks": [{"id":"secret-task","acceptance":["PRIVATE_ACCEPTANCE_CANARY"]}]
                },
                "reason": format!("revision {} {}", index + 1, "x".repeat(2000)),
                "added": (0..100).map(|id| format!("task-{id}-{}", "y".repeat(200))).collect::<Vec<_>>(),
                "removed": ["task-removed"],
                "changed": ["task-changed"],
                "private": "PRIVATE_FIELD_CANARY"
            })
        })
        .collect();
    let board = sanitize_board(json!({
        "tasks": [{
            "id": "task-1",
            "state": "done",
            "result": "PRIVATE_RESULT_CANARY",
            "evidence": ["PRIVATE_EVIDENCE_CANARY"],
            "reason": "PRIVATE_REASON_CANARY"
        }],
        "members": [{"id": "member-1", "agentType": "worker"}],
        "pending": {"member-1": 0},
        "messages": [{"body": "PRIVATE_MESSAGE_CANARY"}],
        "planHistory": entries,
        "private": "PRIVATE_ROOT_CANARY"
    }));
    let encoded = board.to_string();
    for canary in [
        "PRIVATE_GOAL_CANARY",
        "PRIVATE_ACCEPTANCE_CANARY",
        "PRIVATE_FIELD_CANARY",
        "PRIVATE_RESULT_CANARY",
        "PRIVATE_EVIDENCE_CANARY",
        "PRIVATE_REASON_CANARY",
        "PRIVATE_MESSAGE_CANARY",
        "PRIVATE_ROOT_CANARY",
    ] {
        assert!(!encoded.contains(canary), "{encoded}");
    }
    let history = board["planHistory"].as_array().unwrap();
    assert_eq!(history.len(), MAX_PLAN_HISTORY_REVISIONS);
    assert_eq!(history[0]["revision"], 7);
    assert_eq!(history[0]["inputHash"], hash);
    assert!(history[0].get("plan").is_none());
    assert!(history[0].get("private").is_none());
    assert_eq!(history[0]["removed"], json!(["task-removed"]));
    let reason = history[0]["reason"].as_str().unwrap();
    assert!(!reason.contains('\u{0}'));
    assert!(reason.len() <= MAX_PLAN_REASON_BYTES);
    let added = history[0]["added"].as_array().unwrap();
    assert_eq!(added.len(), MAX_PLAN_CHANGE_IDS);
    assert!(
        added
            .iter()
            .all(|id| id.as_str().unwrap().len() <= MAX_PLAN_ID_BYTES)
    );
    let invalid = sanitize_board(json!({
        "planHistory": [
            {"revision": 0, "reason": "zero"},
            {"revision": "one", "reason": "text"},
            {"revision": 2, "inputHash": "not-a-digest", "reason": "clean\u{7}text"}
        ]
    }));
    let history = invalid["planHistory"].as_array().unwrap();
    assert_eq!(history.len(), 1);
    assert!(history[0].get("inputHash").is_none());
    assert_eq!(history[0]["reason"], "clean text");
}

#[test]
fn latest_board_is_lazy_and_returns_none_without_a_snapshot() {
    let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let (repo, _) = repo_fixture(fixture.path());
    let repo_path = repo.workdir().unwrap().to_path_buf();
    let (dir, _) = run_fixture(fixture.path(), &repo_path);
    assert_eq!(latest_board(&dir).unwrap(), None);
    let journal = dir.journal_path();
    if journal.exists() {
        std::fs::remove_file(journal).unwrap();
    }
    assert_eq!(latest_board(&dir).unwrap(), None);
}

#[test]
fn team_stage_applies_verified_tasks_topologically_in_private_area() {
    let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let (repo, base) = repo_fixture(fixture.path());
    let repo_path = repo.workdir().unwrap().to_path_buf();
    let (dir, id) = run_fixture(fixture.path(), &repo_path);
    let tree_a = linked_worktree(
        &repo,
        &dir,
        &id,
        "task-a",
        base,
        &[("a.txt", "changed a\n")],
    );
    let tree_b = linked_worktree(
        &repo,
        &dir,
        &id,
        "task-b",
        base,
        &[("b.txt", "changed b\n")],
    );
    append_finished(&dir, 1, "agent-a", tree_a);
    append_finished(&dir, 2, "agent-b", tree_b);
    let built = board_fixture(vec![
        TaskSpec::new("task-b", "m2", &["b.txt"])
            .agent_id("agent-b")
            .depends_on(&["task-a"]),
        TaskSpec::new("task-a", "m1", &["a.txt"]).agent_id("agent-a"),
    ]);
    append_snapshot(&dir, 99, built.read).unwrap();
    let report = stage(&fixture.path().join("state"), &id).unwrap();
    assert_eq!(report["status"], "staged", "{report}");
    assert_eq!(report["order"], json!(["task-a", "task-b"]));
    assert_eq!(report["application"]["applied"], false);
    assert_eq!(report["application"]["userWorktreeMutated"], false);
    assert_eq!(report["tests"]["executed"], json!([]));
    assert!(report["tests"]["note"].is_string());
    assert_eq!(report["validation"][0]["paths"], true);
    assert!(!report.to_string().contains(SECRET_BODY));
    let staging = PathBuf::from(report["stagingPath"].as_str().unwrap());
    assert_eq!(
        std::fs::read_to_string(staging.join("a.txt"))
            .unwrap()
            .replace("\r\n", "\n"),
        "changed a\n"
    );
    assert_eq!(
        std::fs::read_to_string(staging.join("b.txt"))
            .unwrap()
            .replace("\r\n", "\n"),
        "changed b\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo_path.join("a.txt")).unwrap(),
        "base a\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo_path.join("b.txt")).unwrap(),
        "base b\n"
    );
    let manifest = PathBuf::from(report["manifestPath"].as_str().unwrap());
    assert!(manifest.is_file());
    assert!(!report.to_string().contains(SECRET_BODY));
}

#[test]
fn team_stage_stops_on_conflicts_and_never_mutates_user_worktree() {
    let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let (repo, base) = repo_fixture(fixture.path());
    let repo_path = repo.workdir().unwrap().to_path_buf();
    let (dir, id) = run_fixture(fixture.path(), &repo_path);
    let tree_a = linked_worktree(&repo, &dir, &id, "task-a", base, &[("shared.txt", "one\n")]);
    let tree_b = linked_worktree(&repo, &dir, &id, "task-b", base, &[("shared.txt", "two\n")]);
    append_finished(&dir, 1, "agent-a", tree_a);
    append_finished(&dir, 2, "agent-b", tree_b);
    let built = board_fixture(vec![
        TaskSpec::new("task-a", "m1", &["shared.txt"]).agent_id("agent-a"),
        TaskSpec::new("task-b", "m2", &["shared.txt"])
            .agent_id("agent-b")
            .depends_on(&["task-a"]),
    ]);
    append_snapshot(&dir, 99, built.read).unwrap();
    let error = stage(&fixture.path().join("state"), &id).unwrap_err();
    assert!(error.contains("conflict"), "{error}");
    assert_eq!(
        std::fs::read_to_string(repo_path.join("shared.txt")).unwrap(),
        "base shared\n"
    );
    let manifest_path = manifests(fixture.path()).into_iter().next().unwrap();
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
    assert_eq!(manifest["status"], "conflict", "{manifest}");
    assert_eq!(manifest["conflicts"][0]["taskId"], "task-b");
    assert_eq!(manifest["application"]["applied"], false);
}

#[test]
fn team_stage_rejects_invalid_owner_paths_and_cycles_before_staging() {
    let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let (repo, base) = repo_fixture(fixture.path());
    let repo_path = repo.workdir().unwrap().to_path_buf();
    let (dir, id) = run_fixture(fixture.path(), &repo_path);
    let tree = linked_worktree(&repo, &dir, &id, "task-a", base, &[("b.txt", "outside\n")]);
    append_finished(&dir, 1, "agent-a", tree);
    let built = board_fixture(vec![
        TaskSpec::new("task-a", "m1", &["a.txt"]).agent_id("agent-a"),
    ]);
    let read = encode_mutated(&built, |board| {
        board["tasks"][0]["owner"] = json!("intruder");
    })
    .unwrap();
    append_snapshot(&dir, 99, read).unwrap();
    let error = stage(&fixture.path().join("state"), &id).unwrap_err();
    assert!(error.contains("owner"), "{error}");
    let manifest_path = manifests(fixture.path()).into_iter().next().unwrap();
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
    assert_eq!(manifest["status"], "invalid", "{manifest}");
    assert_eq!(manifest["validation"][0]["owner"], false);
    assert_eq!(manifest["stagingPath"], serde_json::Value::Null);
    assert_eq!(
        std::fs::read_to_string(repo_path.join("b.txt")).unwrap(),
        "base b\n"
    );

    let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let (repo, base) = repo_fixture(fixture.path());
    let repo_path = repo.workdir().unwrap().to_path_buf();
    let (dir, id) = run_fixture(fixture.path(), &repo_path);
    let tree_a = linked_worktree(
        &repo,
        &dir,
        &id,
        "task-a",
        base,
        &[("a.txt", "changed a\n")],
    );
    let tree_b = linked_worktree(
        &repo,
        &dir,
        &id,
        "task-b",
        base,
        &[("b.txt", "changed b\n")],
    );
    append_finished(&dir, 1, "agent-a", tree_a);
    append_finished(&dir, 2, "agent-b", tree_b);
    let built = board_fixture(vec![
        TaskSpec::new("task-a", "m1", &["a.txt"]).agent_id("agent-a"),
        TaskSpec::new("task-b", "m2", &["b.txt"]).agent_id("agent-b"),
    ]);
    let read = encode_mutated(&built, |board| {
        board["tasks"][0]["dependsOn"] = json!(["task-b"]);
        board["tasks"][1]["dependsOn"] = json!(["task-a"]);
    })
    .unwrap();
    append_snapshot(&dir, 99, read).unwrap();
    let error = stage(&fixture.path().join("state"), &id).unwrap_err();
    assert!(error.contains("cycle"), "{error}");
    let manifest_path = manifests(fixture.path()).into_iter().next().unwrap();
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
    assert_eq!(manifest["status"], "invalid", "{manifest}");
    assert_eq!(manifest["stagingPath"], serde_json::Value::Null);
}

#[test]
fn team_stage_rejects_changes_outside_declared_paths_and_base_mismatch() {
    let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let (repo, base) = repo_fixture(fixture.path());
    let repo_path = repo.workdir().unwrap().to_path_buf();
    let (dir, id) = run_fixture(fixture.path(), &repo_path);
    let tree_a = linked_worktree(
        &repo,
        &dir,
        &id,
        "task-a",
        base,
        &[("a.txt", "changed a\n")],
    );
    let tree_b = linked_worktree(&repo, &dir, &id, "task-b", base, &[("b.txt", "outside\n")]);
    append_finished(&dir, 1, "agent-a", tree_a);
    append_finished(&dir, 2, "agent-b", tree_b);
    let built = board_fixture(vec![
        TaskSpec::new("task-a", "m1", &["a.txt"]).agent_id("agent-a"),
        TaskSpec::new("task-b", "m2", &["a.txt"]).agent_id("agent-b"),
    ]);
    append_snapshot(&dir, 99, built.read).unwrap();
    let error = stage(&fixture.path().join("state"), &id).unwrap_err();
    assert!(error.contains("paths"), "{error}");
    let manifest_path = manifests(fixture.path()).into_iter().next().unwrap();
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
    assert_eq!(manifest["status"], "invalid", "{manifest}");
    assert_eq!(manifest["validation"][1]["paths"], false);
}

#[test]
fn team_stage_rejects_mismatched_base_and_foreign_worktrees() {
    let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let (repo, base) = repo_fixture(fixture.path());
    let repo_path = repo.workdir().unwrap().to_path_buf();
    let (dir, id) = run_fixture(fixture.path(), &repo_path);
    let tree_a = linked_worktree(
        &repo,
        &dir,
        &id,
        "task-a",
        base,
        &[("a.txt", "first base\n")],
    );
    std::fs::write(repo_path.join("c.txt"), "second commit\n").unwrap();
    let second = commit_all(&repo, "second");
    let tree_b = linked_worktree(
        &repo,
        &dir,
        &id,
        "task-b",
        second,
        &[("b.txt", "second base\n")],
    );
    append_finished(&dir, 1, "agent-a", tree_a);
    append_finished(&dir, 2, "agent-b", tree_b);
    let built = board_fixture(vec![
        TaskSpec::new("task-a", "m1", &["a.txt"]).agent_id("agent-a"),
        TaskSpec::new("task-b", "m2", &["b.txt"]).agent_id("agent-b"),
    ]);
    append_snapshot(&dir, 99, built.read).unwrap();
    let error = stage(&fixture.path().join("state"), &id).unwrap_err();
    assert!(error.contains("base"), "{error}");
    assert_eq!(
        std::fs::read_to_string(repo_path.join("a.txt")).unwrap(),
        "base a\n"
    );
}

#[test]
fn team_stage_rejects_foreign_branch_and_symlink_changes() {
    let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let (repo, base) = repo_fixture(fixture.path());
    let repo_path = repo.workdir().unwrap().to_path_buf();
    let (dir, id) = run_fixture(fixture.path(), &repo_path);
    let mut tree = linked_worktree(&repo, &dir, &id, "task-a", base, &[("a.txt", "changed\n")]);
    tree.branch = "codex-wf/another-run/task-a".into();
    append_finished(&dir, 1, "agent-a", tree);
    let built = board_fixture(vec![
        TaskSpec::new("task-a", "m1", &["a.txt"]).agent_id("agent-a"),
    ]);
    append_snapshot(&dir, 99, built.read).unwrap();
    let error = stage(&fixture.path().join("state"), &id).unwrap_err();
    assert!(
        error.contains("branch") || error.contains("owned"),
        "{error}"
    );

    #[cfg(unix)]
    {
        let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let (repo, base) = repo_fixture(fixture.path());
        let repo_path = repo.workdir().unwrap().to_path_buf();
        let (dir, id) = run_fixture(fixture.path(), &repo_path);
        let tree = linked_worktree(&repo, &dir, &id, "task-link", base, &[]);
        let outside = fixture.path().join("outside.txt");
        std::fs::write(&outside, "outside").unwrap();
        std::fs::remove_file(tree.path.join("a.txt")).unwrap();
        std::os::unix::fs::symlink(&outside, tree.path.join("a.txt")).unwrap();
        append_finished(&dir, 1, "agent-link", tree);
        let built = board_fixture(vec![
            TaskSpec::new("task-link", "m1", &["a.txt"]).agent_id("agent-link"),
        ]);
        append_snapshot(&dir, 99, built.read).unwrap();
        let error = stage(&fixture.path().join("state"), &id).unwrap_err();
        assert!(error.contains("link"), "{error}");
    }
}
