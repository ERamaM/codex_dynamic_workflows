#![allow(clippy::unwrap_used)] // Isolated cleanup fixtures and assertions only.
use codex_wf::{
    commands::{self, CleanOptions, clean_runs},
    runner::{RunConfig, RunnerState},
};
use std::{
    fs,
    time::{Duration, SystemTime},
};
use wf_store::{RunDir, RunLock};

fn run(root: &std::path::Path, status: &str) -> RunDir {
    let dir = commands::prepare_run(
        root,
        "export const meta={name:'clean',description:'cleanup'}; return 1;",
        &RunConfig::new(root.into(), serde_json::Value::Null, None),
    )
    .unwrap();
    RunnerState {
        status: status.into(),
        pid: None,
        paused: false,
        endpoint: None,
        updated_at: None,
    }
    .save(&dir)
    .unwrap();
    dir
}
fn opts(apply: bool) -> CleanOptions {
    CleanOptions {
        older_than: Duration::ZERO,
        apply,
        now: SystemTime::now() + Duration::from_secs(2),
    }
}
#[test]
fn clean_skips_running_and_kept_worktrees() {
    let root = tempfile::tempdir().unwrap();
    let active = run(root.path(), "running");
    let locked = run(root.path(), "completed");
    let lease = RunLock::acquire(&locked).unwrap();
    let kept = run(root.path(), "completed");
    fs::create_dir_all(kept.path().join("worktrees/valuable")).unwrap();
    fs::write(
        kept.path().join("worktrees/valuable/change.txt"),
        "valuable",
    )
    .unwrap();
    let removable = run(root.path(), "completed");
    let report = clean_runs(root.path(), &opts(true)).unwrap();
    assert!(active.path().exists() && locked.path().exists() && kept.path().exists());
    assert_eq!(
        fs::read_to_string(kept.path().join("worktrees/valuable/change.txt")).unwrap(),
        "valuable"
    );
    assert!(!removable.path().exists());
    assert_eq!(report.removed.len(), 1);
    assert_eq!(report.skipped.len(), 3);
    drop(lease);
}
#[test]
fn clean_recovers_orphaned_cleaning_marker_inside_runs() {
    let root = tempfile::tempdir().unwrap();
    let orphan = run(root.path(), "completed");
    let active = run(root.path(), "completed");
    let lease = RunLock::acquire(&active).unwrap();
    for dir in [&orphan, &active] {
        fs::write(dir.path().join(".cleaning"), []).unwrap();
        assert!(RunLock::acquire(dir).is_err());
    }
    assert!(
        commands::validate_resume(&orphan, true)
            .unwrap_err()
            .contains("manual cleanup")
    );
    let report = clean_runs(root.path(), &opts(true)).unwrap();
    assert!(!orphan.path().exists(), "{report:?}");
    assert!(active.path().exists());
    drop(lease);
}

#[test]
fn dry_run_deletes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let dir = run(root.path(), "completed");
    let before = fs::read(dir.state_path()).unwrap();
    let report = clean_runs(root.path(), &opts(false)).unwrap();
    assert_eq!(report.candidates.len(), 1);
    assert_eq!(report.removed, Vec::<std::path::PathBuf>::new());
    assert_eq!(fs::read(dir.state_path()).unwrap(), before);
    let newer = CleanOptions {
        older_than: Duration::from_hours(24),
        ..opts(true)
    };
    assert_eq!(
        clean_runs(root.path(), &newer).unwrap().removed,
        Vec::<std::path::PathBuf>::new()
    );
}
#[test]
fn cleanup_cli_defaults_to_preview_and_requires_apply() {
    use clap::Parser;
    use codex_wf::cli::{Cli, Command};
    let cli = Cli::try_parse_from(["codex-wf", "clean"]).unwrap();
    assert!(matches!(
        cli.command,
        Command::Clean {
            apply: false,
            older_than: None,
            ..
        }
    ));
    assert!(Cli::try_parse_from(["codex-wf", "clean", "--apply", "--dry-run"]).is_err());
    let cli = Cli::try_parse_from(["codex-wf", "clean", "--older-than", "7", "--apply"]).unwrap();
    assert!(matches!(
        cli.command,
        Command::Clean {
            apply: true,
            older_than: Some(7),
            ..
        }
    ));
}
#[cfg(unix)]
#[test]
fn clean_refuses_linked_content_and_preserves_outside_files() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let dir = run(root.path(), "completed");
    fs::write(outside.path().join("valuable"), "keep").unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("linked")).unwrap();
    assert_eq!(
        clean_runs(root.path(), &opts(true)).unwrap().removed,
        Vec::<std::path::PathBuf>::new()
    );
    assert!(outside.path().join("valuable").is_file() && dir.path().exists());
}
