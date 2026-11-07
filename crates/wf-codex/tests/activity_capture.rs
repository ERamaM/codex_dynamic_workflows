//! One-shot M8 protocol capture, deliberately excluded from normal tests.
#![allow(clippy::unwrap_used, clippy::expect_used)] // Acceptance fixture setup and assertions only.
use std::{path::PathBuf, time::Duration};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use wf_codex::{CodexBackend, Env, resolve_codex};
use wf_core::{AgentBackend, AgentOutcome, AgentSpec, SandboxMode};

#[tokio::test]
#[ignore = "one-shot M8 activity capture consumes quota; temporary CODEX_HOME and CODEX_WF_E2E=1 required"]
async fn capture_real_activity_once() {
    assert_eq!(std::env::var("CODEX_WF_E2E").as_deref(), Ok("1"));
    let root = PathBuf::from(std::env::var_os("CODEX_WF_E2E_ROOT").unwrap())
        .canonicalize()
        .unwrap();
    let home = PathBuf::from(std::env::var_os("CODEX_HOME").unwrap())
        .canonicalize()
        .unwrap();
    assert!(home.starts_with(&root), "only a disposable home is allowed");
    let cwd = root.join("scratch");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::write(cwd.join("seed.txt"), "M8_ACTIVITY_SEED\n").unwrap();
    let run_dir = root.join("capture");
    std::fs::create_dir_all(&run_dir).unwrap();
    let backend = CodexBackend {
        program: resolve_codex(&Env::current()).unwrap(),
        cwd,
        run_dir: run_dir.clone(),
    };
    let mut spec = AgentSpec::new(
        "This is an explicitly authorized protocol capture in an isolated scratch directory. Do only these tiny local operations. If a plan tool is available, use it to create and then complete a short plan. Read seed.txt. Execute a shell command which prints M8_EXPECTED_FAILURE and exits 7, then a separate successful command printing M8_EXPECTED_SUCCESS. Use the file-editing/apply_patch tool to create created.txt with M8_ACTIVITY_CREATED. Use relative paths; do not read or edit anything outside this scratch directory. Briefly consider the steps, then perform them. Do not simulate tool calls. Finally respond M8_ACTIVITY_DONE and say honestly if an operation was blocked.",
    );
    spec.agent_id = Some("activity-capture".into());
    spec.sandbox = SandboxMode::WorkspaceWrite;
    spec.effort = Some("xhigh".into());
    let cancel = CancellationToken::new();
    let (tx, mut rx) = mpsc::channel(128);
    let reader = tokio::spawn(async move {
        let mut count = 0;
        while rx.recv().await.is_some() {
            count += 1;
        }
        count
    });
    let future = backend.run(spec, tx, cancel.clone());
    tokio::pin!(future);
    let outcome = tokio::select! {
        outcome = &mut future => outcome,
        () = tokio::time::sleep(Duration::from_secs(240)) => {
            cancel.cancel();
            future.await
        }
    };
    let report = serde_json::json!({
        "outcome": outcome,
        "normalizedEvents": reader.await.unwrap(),
        "rawTrace": run_dir.join("agents/activity-capture.jsonl"),
        "createdFileExists": root.join("scratch/created.txt").is_file(),
        "requestedEffort": "xhigh",
    });
    std::fs::write(
        root.join("capture-report.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    assert!(
        matches!(outcome, AgentOutcome::Completed { .. }),
        "capture failed; inspect the private normalized report"
    );
}
