#![allow(clippy::unwrap_used, clippy::expect_used)] // Offline Git CLI fixtures and assertions only.
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use wf_core::{AgentOutcome, WorktreeInfo};
use wf_store::{Journal, JournalEntry, RunDir};

#[path = "support/team_fixture.rs"]
mod team_fixture;
use team_fixture::{MemberSpec, TaskSpec, build_team};

fn git(cwd: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            command.env_remove(name);
        }
    }
    let output = command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", cwd.join("no-user-config"))
        .current_dir(cwd)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .expect("git must launch");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn init_repo(root: &Path, object_format: &str, expected_id_len: usize) -> (PathBuf, String) {
    let repo = root.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let object_arg = format!("--object-format={object_format}");
    git(
        &repo,
        &["init", "--initial-branch=main", object_arg.as_str()],
    );
    for (key, value) in [
        ("user.name", "Fixture"),
        ("user.email", "fixture@example.invalid"),
        ("commit.gpgSign", "false"),
        ("core.autocrlf", "false"),
        ("core.hooksPath", ".git/hooks"),
    ] {
        git(&repo, &["config", key, value]);
    }
    fs::write(repo.join("tracked.txt"), "base\n").unwrap();
    fs::write(repo.join("keep.txt"), "keep\n").unwrap();
    git(&repo, &["add", "tracked.txt", "keep.txt"]);
    git(&repo, &["commit", "-m", "base"]);
    let base = git(&repo, &["rev-parse", "HEAD"]).trim().to_owned();
    assert_eq!(base.len(), expected_id_len, "{object_format}");
    assert!(
        base.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "{object_format}: {base}"
    );
    (repo, base)
}

fn prepare_run_fixture(root: &Path, repo: &Path) -> (RunDir, String, PathBuf) {
    let state = root.join("state");
    let config = codex_wf::runner::RunConfig::new(repo.to_path_buf(), Value::Null, None);
    let dir = codex_wf::commands::prepare_run(
        &state,
        "export const meta={name:'m23-git-sha',description:'fixture'}; return 1;",
        &config,
    )
    .unwrap();
    codex_wf::runner::RunnerState {
        status: "completed".into(),
        pid: None,
        paused: false,
        endpoint: None,
        updated_at: None,
    }
    .save(&dir)
    .unwrap();
    let run_id = codex_wf::commands::run_id(&dir).unwrap();
    (dir, run_id, state)
}

fn changed_worktree(repo: &Path, dir: &RunDir, run_id: &str) -> WorktreeInfo {
    let path = dir.path().join("worktrees/tree-agent-1");
    let worktree =
        wf_codex::Worktree::create_named(repo, &path, &format!("codex-wf/{run_id}/agent-1"))
            .unwrap();
    fs::write(worktree.path().join("tracked.txt"), "changed\n").unwrap();
    fs::write(worktree.path().join("added.txt"), "added file\n").unwrap();
    let info = worktree.finish().unwrap();
    assert!(info.changed);
    info
}

fn append_finished(dir: &RunDir, tree: &WorktreeInfo) {
    let mut journal = Journal::open(dir.journal_path()).unwrap();
    journal
        .append(&JournalEntry::AgentFinished {
            seq: 1,
            agent_id: "agent-1".into(),
            outcome: AgentOutcome::Completed {
                text: "done".into(),
                value: None,
                worktree: Some(tree.clone()),
            },
            tokens: 0,
            usage: None,
        })
        .unwrap();
}

fn append_board(dir: &RunDir) {
    let built = build_team(
        &[
            MemberSpec::new("builder", "worker"),
            MemberSpec::new("verifier", "worker"),
        ],
        &[TaskSpec::new("task-a", "builder", &["tracked.txt", "added.txt"]).agent_id("agent-1")],
        &[],
    )
    .unwrap();
    team_fixture::append_snapshot(dir, 2, built.read).unwrap();
}

fn apply_cli(root: &Path, state: &Path, run_id: &str, flags: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_codex-wf"))
        .args(["apply", run_id, "agent-1"])
        .args(flags)
        .env("CODEX_WF_HOME", state)
        .env("CODEX_HOME", root.join("codex-home"))
        .output()
        .expect("codex-wf must launch")
}

#[test]
fn team_stage_creates_and_applies_worktree_patch_in_both_formats() {
    for (object_format, expected_len) in [("sha1", 40), ("sha256", 64)] {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let (repo, base) = init_repo(root, object_format, expected_len);
        let (dir, run_id, state) = prepare_run_fixture(root, &repo);
        let tree = changed_worktree(&repo, &dir, &run_id);
        append_finished(&dir, &tree);
        append_board(&dir);

        let report = codex_wf::commands::team::stage(&state, &run_id).unwrap();
        assert_eq!(report["status"], "staged", "{object_format}: {report}");
        assert_eq!(report["baseCommit"], base, "{object_format}");
        let staging = PathBuf::from(report["stagingPath"].as_str().unwrap());
        assert_eq!(
            fs::read_to_string(staging.join("tracked.txt"))
                .unwrap()
                .replace("\r\n", "\n"),
            "changed\n",
            "{object_format}"
        );
        assert_eq!(
            fs::read_to_string(staging.join("added.txt"))
                .unwrap()
                .replace("\r\n", "\n"),
            "added file\n",
            "{object_format}"
        );
        assert_eq!(
            fs::read_to_string(repo.join("tracked.txt")).unwrap(),
            "base\n",
            "{object_format}"
        );
        assert!(!repo.join("added.txt").exists(), "{object_format}");
    }
}

#[test]
fn apply_command_creates_and_applies_worktree_patch_in_both_formats() {
    for (object_format, expected_len) in [("sha1", 40), ("sha256", 64)] {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let (repo, base) = init_repo(root, object_format, expected_len);
        let (dir, run_id, state) = prepare_run_fixture(root, &repo);
        let tree = changed_worktree(&repo, &dir, &run_id);
        append_finished(&dir, &tree);

        let checked = apply_cli(root, &state, &run_id, &["--check"]);
        assert!(
            checked.status.success(),
            "{object_format}: {}",
            String::from_utf8_lossy(&checked.stderr)
        );
        assert_eq!(
            fs::read_to_string(repo.join("tracked.txt")).unwrap(),
            "base\n",
            "{object_format}"
        );
        assert!(!repo.join("added.txt").exists(), "{object_format}");

        let applied = apply_cli(root, &state, &run_id, &[]);
        assert!(
            applied.status.success(),
            "{object_format}: {}",
            String::from_utf8_lossy(&applied.stderr)
        );
        assert_eq!(
            fs::read_to_string(repo.join("tracked.txt"))
                .unwrap()
                .replace("\r\n", "\n"),
            "changed\n",
            "{object_format}"
        );
        assert_eq!(
            fs::read_to_string(repo.join("added.txt"))
                .unwrap()
                .replace("\r\n", "\n"),
            "added file\n",
            "{object_format}"
        );
        assert_eq!(
            fs::read_to_string(repo.join("keep.txt")).unwrap(),
            "keep\n",
            "{object_format}"
        );
        assert_eq!(
            git(&repo, &["rev-parse", "HEAD"]).trim(),
            base,
            "{object_format}"
        );
    }
}

#[test]
fn staging_and_apply_reject_truncated_base_ids_in_both_formats() {
    for (object_format, expected_len) in [("sha1", 40), ("sha256", 64)] {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let (repo, base) = init_repo(root, object_format, expected_len);
        let (dir, run_id, state) = prepare_run_fixture(root, &repo);
        let mut tree = changed_worktree(&repo, &dir, &run_id);
        let truncated_len = if expected_len == 64 { 40 } else { 12 };
        tree.base_commit = Some(base[..truncated_len].to_owned());
        append_finished(&dir, &tree);
        append_board(&dir);

        let error = codex_wf::commands::team::stage(&state, &run_id).unwrap_err();
        assert!(
            error.contains("exact full object id"),
            "{object_format}: {error}"
        );

        let output = apply_cli(root, &state, &run_id, &["--check"]);
        assert!(!output.status.success(), "{object_format}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("exact full object id"),
            "{object_format}: {stderr}"
        );
    }
}
