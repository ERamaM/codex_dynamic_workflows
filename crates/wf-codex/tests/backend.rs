#![cfg(feature = "test-process")]
#![allow(clippy::unwrap_used, clippy::expect_used)] // Test assertions only.
use std::{path::PathBuf, time::Duration};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use wf_codex::{CodexBackend, Env, build_command, resolve_codex};
use wf_core::{AgentBackend, AgentOutcome, AgentSpec, SandboxMode};

fn backend(root: &std::path::Path) -> CodexBackend {
    CodexBackend {
        program: PathBuf::from(env!("CARGO_BIN_EXE_wf-test-process")),
        cwd: root.into(),
        run_dir: root.into(),
    }
}

#[test]
fn command_sends_prompt_only_by_stdin_and_disables_own_mcp() {
    let mut spec = AgentSpec::new("quotes \" café\nnext line");
    spec.sandbox = SandboxMode::WorkspaceWrite;
    spec.model = Some("test-model".into());
    spec.effort = Some("high".into());
    let cmd = build_command(&backend(std::path::Path::new(".")), &spec, None);
    assert_eq!(cmd.stdin, spec.prompt);
    let args: Vec<_> = cmd.args.iter().map(|s| s.to_string_lossy()).collect();
    assert!(
        args.iter()
            .all(|s| !s.contains("quotes") && !s.contains("bypass") && !s.contains("danger-full"))
    );
    assert!(
        args.iter()
            .any(|s| s.starts_with("mcp_servers.codex-wf={") && s.contains("enabled=false"))
    );
    assert!(
        args.windows(2)
            .any(|w| w == ["--sandbox", "workspace-write"])
    );
    assert!(args.windows(2).any(|w| w == ["--model", "test-model"]));
}

#[test]
fn rejects_codex_from_mnt_in_wsl() {
    let env = Env {
        path: vec![PathBuf::from("/mnt/c/bin")],
        wsl: true,
        override_program: Some(PathBuf::from("/mnt/c/bin/codex")),
    };
    assert!(resolve_codex(&env).unwrap_err().contains("native Linux"));
}

#[test]
fn disabled_mcp_has_transport_even_before_installation() {
    let cmd = build_command(
        &backend(std::path::Path::new(".")),
        &AgentSpec::new("test"),
        None,
    );
    let entry = cmd.args.iter().find_map(|arg| {
        arg.to_str()
            .and_then(|s| s.strip_prefix("mcp_servers.codex-wf="))
    });
    assert!(
        entry.is_some(),
        "a disabled server still requires a transport"
    );
    let entry = entry.unwrap();
    assert!(entry.contains("command="));
    assert!(entry.contains("enabled=false"));
    assert!(!cmd.args.iter().any(|a| a == "mcp_servers={}"));
}

#[tokio::test]
async fn prompt_with_quotes_newlines_accents_and_large_size_arrives_intact() {
    let root = tempfile::Builder::new()
        .prefix("wf café space ")
        .tempdir()
        .unwrap();
    let prompt = format!("echo:{}", "\" café\n".repeat(131_072));
    let (tx, mut rx) = mpsc::channel(64);
    let result = backend(root.path())
        .run(AgentSpec::new(&prompt), tx, CancellationToken::new())
        .await;
    assert!(matches!(result, AgentOutcome::Completed { text, .. } if text == prompt));
    assert!(rx.recv().await.is_some());
}

#[tokio::test]
async fn crash_without_final_event_is_failed_with_stderr_tail() {
    let root = tempfile::tempdir().unwrap();
    let (tx, _rx) = mpsc::channel(64);
    let result = backend(root.path())
        .run(AgentSpec::new("crash"), tx, CancellationToken::new())
        .await;
    assert!(
        matches!(result, AgentOutcome::Failed { reason, retryable: false } if reason.contains("test process crashed"))
    );
}

#[tokio::test]
async fn cancel_kills_process_tree() {
    let root = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::channel(64);
    let backend = backend(root.path());
    let cancel = CancellationToken::new();
    let child_cancel = cancel.clone();
    let task =
        tokio::spawn(async move { backend.run(AgentSpec::new("tree"), tx, child_cancel).await });
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    cancel.cancel();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap(),
        AgentOutcome::Stopped
    );
    let before = std::fs::read(root.path().join("ticks")).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        std::fs::read(root.path().join("ticks")).unwrap(),
        before,
        "grandchild still writing after stop"
    );
}

#[tokio::test]
async fn cwd_with_spaces_and_accents_works() {
    let root = tempfile::Builder::new()
        .prefix("wf café space ")
        .tempdir()
        .unwrap();
    let (tx, _rx) = mpsc::channel(64);
    let result = backend(root.path())
        .run(AgentSpec::new("cwd"), tx, CancellationToken::new())
        .await;
    let expected = root
        .path()
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(matches!(result, AgentOutcome::Completed { text, .. } if text == expected));
}

#[tokio::test]
async fn dropping_backend_future_also_kills_process_tree() {
    let root = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::channel(64);
    let backend = backend(root.path());
    let task = tokio::spawn(async move {
        backend
            .run(AgentSpec::new("tree"), tx, CancellationToken::new())
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    tokio::time::sleep(Duration::from_millis(100)).await;
    let before = std::fs::read(root.path().join("ticks")).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(std::fs::read(root.path().join("ticks")).unwrap(), before);
}

#[tokio::test]
async fn worktree_outside_git_fails_only_that_agent() {
    let root = tempfile::tempdir().unwrap();
    let mut spec = AgentSpec::new("cwd");
    spec.isolation = Some(wf_core::Isolation::Worktree);
    let (tx, _rx) = mpsc::channel(64);
    let result = backend(root.path())
        .run(spec, tx, CancellationToken::new())
        .await;
    assert!(
        matches!(result, AgentOutcome::Failed { reason, .. } if reason.contains("Git repository"))
    );
    let (tx, _rx) = mpsc::channel(64);
    assert!(matches!(
        backend(root.path())
            .run(AgentSpec::new("cwd"), tx, CancellationToken::new())
            .await,
        AgentOutcome::Completed { .. }
    ));
}
