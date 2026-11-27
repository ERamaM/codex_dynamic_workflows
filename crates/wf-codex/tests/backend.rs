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
    assert!(args.iter().any(|arg| arg == "--model=test-model"));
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
fn resolve_codex_continues_path_after_bad_candidate_and_finds_native_program() {
    let root = tempfile::tempdir().unwrap();
    let bad = root.path().join("bad");
    let good = root.path().join("good");
    std::fs::create_dir(&bad).unwrap();
    std::fs::create_dir(&good).unwrap();
    let program = if cfg!(windows) {
        std::fs::write(bad.join("codex.cmd"), []).unwrap();
        std::fs::write(good.join("codex.cmd"), []).unwrap();
        let (arch, triple) = if cfg!(target_arch = "aarch64") {
            ("arm64", "aarch64-pc-windows-msvc")
        } else {
            ("x64", "x86_64-pc-windows-msvc")
        };
        let bin = good.join(format!(
            "node_modules/@openai/codex-win32-{arch}/vendor/{triple}/bin"
        ));
        std::fs::create_dir_all(&bin).unwrap();
        bin.join("codex.exe")
    } else {
        std::fs::write(bad.join("codex"), []).unwrap();
        good.join("codex")
    };
    std::fs::write(&program, []).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(bad.join("codex"), std::fs::Permissions::from_mode(0o600))
            .unwrap();
    }
    let environment = Env {
        path: vec![bad, good],
        wsl: false,
        override_program: None,
    };
    assert_eq!(resolve_codex(&environment).unwrap(), program);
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
        matches!(result, AgentOutcome::Failed { reason, retryable: false, .. } if reason.contains("test process crashed"))
    );
}

#[tokio::test]
async fn broken_pipe_on_early_exit_preserves_turn_failed_and_stderr() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("early-failure"), []).unwrap();
    let (tx, _rx) = mpsc::channel(64);
    let mut spec = AgentSpec::new("x".repeat(2 * 1024 * 1024));
    spec.agent_id = Some("early-failure".into());
    let result = backend(root.path())
        .run(spec, tx, CancellationToken::new())
        .await;
    assert!(
        matches!(result, AgentOutcome::Failed { reason, retryable: true, .. } if reason == "fixture refused before reading stdin")
    );
    assert!(
        std::fs::read_to_string(root.path().join("agents/early-failure.stderr"))
            .unwrap()
            .contains("fixture stderr before exit")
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
