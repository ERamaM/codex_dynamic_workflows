//! Replay an authentic M7 engine/process-helper run, not a Codex/model acceptance.
#![allow(clippy::unwrap_used)] // Historical fixtures and bounded in-memory render assertions only.
use std::sync::Arc;
use wf_core::{
    AgentOutcome, Limits, RunEvent, RunStatus,
    fake::{FakeBackend, FakePlan},
};
use wf_engine::{ReusePolicy, RunInput, Scheduler, parse_script, run_workflow};
use wf_store::{RunDir, RunSink, read_journal};
const SOURCE: &str = include_str!("fixtures/m7-linux-hardkill/script.js");
const JOURNAL: &str = include_str!("fixtures/m7-linux-hardkill/journal.jsonl");
const EVENTS: &str = include_str!("fixtures/m7-linux-hardkill/events.jsonl");

#[test]
fn real_m7_events_render_in_new_panel_at_60_and_120_columns() {
    let mut model = wf_tui::RunModel::default();
    for line in EVENTS.lines() {
        model.apply(&serde_json::from_str::<RunEvent>(line).unwrap());
    }
    assert!(model.agents["agent-1"].reused);
    assert_eq!(model.agents["agent-1"].activity.len(), 0);
    assert_eq!(model.agents["agent-1"].spec.resolved_type, None);
    for width in [60, 120] {
        for view in [
            wf_tui::View::Progress,
            wf_tui::View::Detail {
                agent: "agent-1".into(),
            },
        ] {
            let models = [model.clone()];
            let state = wf_tui::RenderState::new(&models, &view);
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 35)).unwrap();
            terminal
                .draw(|frame| wf_tui::render(frame, &state))
                .unwrap();
            let text = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect::<String>();
            assert!(text.contains("kill-resume"));
            if matches!(view, wf_tui::View::Detail { .. }) {
                assert!(text.contains("Reused: no activity"));
            }
        }
    }
}

#[tokio::test]
async fn real_m7_journal_reuses_same_successful_agent_in_m8() {
    let temp = tempfile::tempdir().unwrap();
    let dir = RunDir::create(temp.path(), "legacy-m7").unwrap();
    std::fs::write(dir.journal_path(), JOURNAL).unwrap();
    let entries = read_journal(dir.journal_path()).unwrap();
    let policy = ReusePolicy::from_journal(&entries).unwrap();
    assert_eq!(policy.cached_count(), 1);
    let sink = Arc::new(RunSink::acquire(&dir).unwrap());
    let backend = Arc::new(FakeBackend::new(vec![FakePlan {
        delay: std::time::Duration::ZERO,
        events: vec![],
        outcome: AgentOutcome::Completed {
            text: "pending helper completed".into(),
            value: None,
            worktree: None,
        },
    }]));
    let scheduler = Arc::new(
        Scheduler::new(backend.clone(), Limits::default(), None)
            .unwrap()
            .with_sink(sink)
            .with_reuse(policy)
            .unwrap(),
    );
    let out = run_workflow(
        RunInput {
            root_identity: None,
            script: parse_script(SOURCE).unwrap(),
            args: serde_json::Value::Null,
            budget_total: None,
            limits: Limits::default(),
        },
        scheduler.clone(),
    )
    .await;
    assert_eq!(out.status, RunStatus::Completed);
    assert_eq!(out.result, "fast");
    let requests = backend.requests().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].prompt, "panel-wait");
    assert_eq!(
        wf_store::read_events(&dir)
            .unwrap()
            .iter()
            .filter(|event| matches!(event,RunEvent::AgentReused {id,..} if id=="agent-1"))
            .count(),
        1
    );
}
