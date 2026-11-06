//! Quota-consuming acceptance tests. Run only at the authorized milestone gates.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)] // Test assertions only.
use std::{
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};
use wf_core::{AgentOutcome, RunEvent};
use wf_store::RunDir;

struct Session {
    root: PathBuf,
    home: PathBuf,
}
impl Session {
    fn new(source: &str) -> Self {
        assert_eq!(
            std::env::var("CODEX_WF_E2E").as_deref(),
            Ok("1"),
            "quota tests require CODEX_WF_E2E=1"
        );
        let base = PathBuf::from(
            std::env::var_os("CODEX_WF_E2E_ROOT").expect("explicit disposable test root required"),
        )
        .canonicalize()
        .unwrap();
        let home =
            PathBuf::from(std::env::var_os("CODEX_HOME").expect("temporary CODEX_HOME required"))
                .canonicalize()
                .unwrap();
        assert!(
            home.starts_with(&base),
            "CODEX_HOME must be inside the disposable E2E root"
        );
        let root = base.join(format!("m2-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("cwd café space")).unwrap();
        std::fs::write(root.join("workflow.js"), source).unwrap();
        Self { root, home }
    }
    fn cli(&self, args: &[&std::ffi::OsStr]) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_codex-wf"))
            .args(args)
            .env("CODEX_WF_HOME", self.root.join("state"))
            .env("CODEX_HOME", &self.home)
            .output()
            .unwrap();
        std::fs::write(self.root.join("last-cli.stderr"), &output.stderr).unwrap();
        assert!(
            output.status.success(),
            "CLI failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().into()
    }
    fn start(&self) -> RunDir {
        let path = self.root.join("workflow.js");
        let cwd = self.root.join("cwd café space");
        let id = self.cli(&[
            "run".as_ref(),
            path.as_os_str(),
            "--cwd".as_ref(),
            cwd.as_os_str(),
            "--yes".as_ref(),
        ]);
        RunDir::open(self.root.join("state"), &id).unwrap()
    }
}
fn finished(dir: &RunDir) -> usize {
    wf_store::read_events(dir)
        .unwrap()
        .iter()
        .filter(|e| matches!(e, RunEvent::RunFinished { .. }))
        .count()
}
fn wait(dir: &RunDir, previous: usize) -> codex_wf::runner::RunnerState {
    let start = Instant::now();
    loop {
        let state = codex_wf::runner::status(dir).unwrap();
        if finished(dir) > previous
            && matches!(state.status.as_str(), "completed" | "failed" | "stopped")
        {
            return state;
        }
        assert!(
            start.elapsed() < Duration::from_secs(180),
            "runner did not finish; inspect {}",
            dir.path().display()
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}
fn id(dir: &RunDir) -> String {
    codex_wf::commands::run_id(dir).unwrap()
}

#[test]
#[ignore = "consumes Codex quota; authorized milestone gate and temporary CODEX_HOME only"]
fn e2e_three_agents_with_schema() {
    let session = Session::new(include_str!("workflows/three-agents.js"));
    let dir = session.start();
    assert_eq!(wait(&dir, 0).status, "completed");
    let result: serde_json::Value = codex_wf::runner::read_json(&dir.result_path()).unwrap();
    assert_eq!(
        result["result"],
        serde_json::json!([{"index":1},{"index":2},{"index":3}])
    );
    let events = wf_store::read_events(&dir).unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(
                e,
                RunEvent::AgentFinished {
                    outcome: AgentOutcome::Completed { .. },
                    ..
                }
            ))
            .count(),
        3
    );
    let tokens: u64 = events
        .iter()
        .filter_map(|e| {
            if let RunEvent::AgentUpdate {
                event: wf_core::AgentEvent::Tokens { input, output },
                ..
            } = e
            {
                Some(input + output)
            } else {
                None
            }
        })
        .sum();
    assert!(tokens > 0, "no real usage reported");
    eprintln!("E2E evidence: {} (tokens {tokens})", dir.path().display());
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "consumes Codex quota; authorized milestone gate and temporary CODEX_HOME only"]
async fn e2e_stop_and_resume_reuses_completed() {
    let source = "export const meta={name:'resume',description:'Real stop and reuse',sandbox:'read-only'}; const schema={type:'object',properties:{step:{type:'integer'}},required:['step'],additionalProperties:false}; const first=await agent('Return JSON with step equal to 1. No tools.',{schema}); const second=await agent('Return JSON with step equal to 2. No tools.',{schema}); return [first,second];";
    let session = Session::new(source);
    let dir = session.start();
    let started = Instant::now();
    loop {
        let events = wf_store::read_events(&dir).unwrap();
        let first_done=events.iter().any(|e|matches!(e,RunEvent::AgentFinished {id,outcome:AgentOutcome::Completed {..}} if id=="agent-1"));
        // Require a real Codex thread after the first durable completion.
        let second_live = events
            .iter()
            .any(|e| matches!(e,RunEvent::AgentUpdate {id,event:wf_core::AgentEvent::Started {..}} if id=="agent-2"));
        let second_done = events
            .iter()
            .any(|e| matches!(e,RunEvent::AgentFinished {id,..} if id=="agent-2"));
        if first_done && second_live && !second_done {
            break;
        }
        assert!(
            finished(&dir) == 0 && started.elapsed() < Duration::from_secs(120),
            "did not observe first complete and second live; inspect {}",
            dir.path().display()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    codex_wf::control::send(&dir, &wf_core::ControlCommand::Stop)
        .await
        .unwrap();
    assert_eq!(wait(&dir, 0).status, "stopped");
    let before = wf_store::read_events(&dir).unwrap();
    assert!(before.iter().any(|event|matches!(event,RunEvent::AgentFinished {id,outcome:AgentOutcome::Stopped} if id=="agent-2")));
    let starts = before
        .iter()
        .filter(|e| matches!(e, RunEvent::AgentStarted { .. }))
        .count();
    let previous = finished(&dir);
    let run_id = id(&dir);
    assert_eq!(
        session.cli(&["resume".as_ref(), run_id.as_ref(), "--yes".as_ref()]),
        run_id
    );
    assert_eq!(wait(&dir, previous).status, "completed");
    let events = wf_store::read_events(&dir).unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, RunEvent::AgentStarted { .. }))
            .count(),
        starts + 1
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e,RunEvent::AgentReused {id,..} if id=="agent-1"))
    );
    let result: serde_json::Value = codex_wf::runner::read_json(&dir.result_path()).unwrap();
    assert_eq!(result["result"], serde_json::json!([{"step":1},{"step":2}]));
    eprintln!("E2E stop/resume evidence: {}", dir.path().display());
}
