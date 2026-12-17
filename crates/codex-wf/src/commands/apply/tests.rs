#![allow(clippy::unwrap_used, clippy::too_many_lines)] // Offline apply checkpoint fixtures.
use super::*;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use wf_core::{AgentOutcome, WorktreeInfo};
use wf_store::{Journal, JournalEntry, RunDir};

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

fn repo_fixture(root: &Path) -> (PathBuf, git2::Repository, git2::Oid) {
    let repo_path = root.join("repo");
    std::fs::create_dir(&repo_path).unwrap();
    let repo = git2::Repository::init(&repo_path).unwrap();
    std::fs::write(repo_path.join("tracked.txt"), "original\n").unwrap();
    std::fs::write(repo_path.join(".gitignore"), "ignored.txt\n").unwrap();
    let base = commit_all(&repo, "base");
    (repo_path, repo, base)
}

fn run_fixture(root: &Path, repo_path: &Path) -> (RunDir, String, PathBuf) {
    let config = crate::runner::RunConfig::new(repo_path.to_path_buf(), json!(null), None);
    let dir = crate::commands::prepare_run(
        root,
        "export const meta={name:'m19-apply',description:'fixture'};return 1;",
        &config,
    )
    .unwrap();
    let id = crate::commands::run_id(&dir).unwrap();
    let tree_path = dir.path().join("worktrees/tree-agent-1");
    (dir, id, tree_path)
}

fn append_finished(dir: &RunDir, tree: WorktreeInfo) {
    let mut journal = Journal::open(dir.journal_path()).unwrap();
    journal
        .append(&JournalEntry::AgentFinished {
            seq: 1,
            agent_id: "agent-1".into(),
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

fn values_for_key<'a>(value: &'a Value, key: &str, found: &mut Vec<&'a Value>) {
    match value {
        Value::Object(map) => {
            for (name, child) in map {
                if name == key {
                    found.push(child);
                }
                values_for_key(child, key, found);
            }
        }
        Value::Array(items) => {
            for child in items {
                values_for_key(child, key, found);
            }
        }
        _ => {}
    }
}

fn key_values<'a>(value: &'a Value, key: &str) -> Vec<&'a Value> {
    let mut found = Vec::new();
    values_for_key(value, key, &mut found);
    found
}

#[test]
fn apply_captures_checkpoint_before_authorized_mutation_and_excludes_unsafe_paths() {
    let fixture = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let root = fixture.path();
    let (repo_path, _repo, _base) = repo_fixture(root);
    let state_root = root.join("state");
    let (dir, id, tree_path) = run_fixture(&state_root, &repo_path);
    let tree =
        wf_codex::Worktree::create_named(&repo_path, &tree_path, &format!("codex-wf/{id}/agent-1"))
            .unwrap();
    std::fs::write(tree.path().join("tracked.txt"), "changed\n").unwrap();
    std::fs::write(tree.path().join("added.txt"), "new file\n").unwrap();
    std::fs::write(tree.path().join(".env"), "SECRET_CANARY=1\n").unwrap();
    std::fs::write(tree.path().join("ignored.txt"), "ignored\n").unwrap();
    let info = tree.finish().unwrap();
    append_finished(&dir, info);

    let checked = apply(&state_root, &id, "agent-1", true, true).unwrap();
    assert!(checked.contains("applies cleanly"));
    let listed_after_check = wf_store::checkpoint::list(&dir).unwrap();
    assert!(
        key_values(&listed_after_check, "kind")
            .iter()
            .all(|value| value.as_str() != Some("apply")),
        "{listed_after_check}"
    );

    let applied = apply(&state_root, &id, "agent-1", false, true).unwrap();
    assert!(applied.contains("Applied worktree patch"));
    assert_eq!(
        std::fs::read_to_string(repo_path.join("tracked.txt"))
            .unwrap()
            .replace("\r\n", "\n"),
        "changed\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo_path.join("added.txt"))
            .unwrap()
            .replace("\r\n", "\n"),
        "new file\n"
    );

    let listed = wf_store::checkpoint::list(&dir).unwrap();
    let text = listed.to_string();
    let apply_kinds: Vec<_> = key_values(&listed, "kind")
        .into_iter()
        .filter(|value| value.as_str() == Some("apply"))
        .collect();
    assert_eq!(apply_kinds.len(), 1, "{text}");
    assert!(
        key_values(&listed, "partial")
            .iter()
            .any(|value| value.as_bool() == Some(true)),
        "{text}"
    );
    let id = listed["checkpoints"][0]["checkpointId"].as_str().unwrap();
    let data = std::fs::read_to_string(dir.path().join(format!("checkpoints/{id}.json"))).unwrap();
    assert!(!data.contains("SECRET_CANARY"));
    assert!(!data.contains("ignored.txt"));
    assert!(!data.contains(".env"));
    let listed: Value = serde_json::from_str(&data).unwrap();
    for key in ["sourceHash", "configHash", "inputHash"] {
        assert!(
            key_values(&listed, key)
                .iter()
                .any(|value| value.as_str().is_some_and(|hash| hash.len() == 64)),
            "missing {key}: {text}"
        );
    }
}

#[test]
fn capture_path_validation_rejects_links_and_out_of_scope_names() {
    assert!(normalize_changed_path("../escape.txt").is_err());
    assert!(normalize_changed_path("/absolute.txt").is_err());
    assert!(normalize_changed_path(".git/config").is_err());
    assert!(is_secret_path(".env"));
    assert!(is_secret_path("nested/id_rsa"));
    assert!(is_secret_path(".ssh/known_hosts"));
    assert!(!is_secret_path("src/env.rs"));
}
