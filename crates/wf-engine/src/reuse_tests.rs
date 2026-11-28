use crate::{
    EngineHost, ReuseDecision, ReusePolicy, RunInput, RunStatus, Scheduler, parse_script,
    run_workflow,
};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc, time::Duration};
use wf_core::{
    AgentEvent, AgentOutcome, AgentSpec, Isolation, Limits, SandboxMode, WorktreeInfo, agent_key,
    fake::{FakeBackend, FakePlan},
};
use wf_store::{JournalEntry, RunDir, RunSink, read_journal};

fn history(specs: &[(AgentSpec, bool)], order: &[usize]) -> Vec<JournalEntry> {
    let mut entries = vec![];
    for (i, (spec, _)) in specs.iter().enumerate() {
        entries.push(JournalEntry::AgentStarted {
            seq: (i + 1) as u64,
            agent_id: format!("agent-{}", i + 1),
            key: agent_key(spec, 0),
            sandbox: spec.sandbox,
            isolated: spec.isolation.is_some(),
            phase: spec.phase.clone(),
        });
    }
    for (rank, &i) in order.iter().enumerate() {
        let outcome = if specs[i].1 {
            AgentOutcome::Completed {
                text: format!("result-{i}"),
                value: None,
                worktree: None,
            }
        } else {
            AgentOutcome::Failed {
                reason: "failure".into(),
                kind: wf_core::FailureKind::Generic,
                retryable: false,
            }
        };
        entries.push(JournalEntry::AgentFinished {
            seq: (specs.len() + rank + 1) as u64,
            agent_id: format!("agent-{}", i + 1),
            outcome,
            tokens: 3,
            usage: None,
        });
    }
    entries
}

#[test]
fn unchanged_script_reuses_everything() {
    let specs = vec![(AgentSpec::new("a"), true), (AgentSpec::new("b"), true)];
    let mut policy = ReusePolicy::from_journal(&history(&specs, &[1, 0])).unwrap();
    for (spec, _) in &specs {
        assert!(matches!(
            policy.decide(&agent_key(spec, 0), spec),
            ReuseDecision::Reuse(_)
        ));
    }
}

#[test]
fn reuse_invalidates_readonly_after_uncertain_write_in_later_revision() {
    let reader = AgentSpec::new("read affected file");
    let mut writer = AgentSpec::new("write affected file");
    writer.sandbox = SandboxMode::WorkspaceWrite;
    let mut entries = history(&[(reader.clone(), true)], &[0]);
    entries.push(JournalEntry::ScriptRevision {
        revision: 2,
        sha256: "b".repeat(64),
    });
    entries.push(JournalEntry::AgentStarted {
        seq: 3,
        agent_id: "agent-2".into(),
        key: agent_key(&writer, 0),
        sandbox: SandboxMode::WorkspaceWrite,
        isolated: false,
        phase: None,
    });
    let mut policy = ReusePolicy::from_journal(&entries).unwrap();
    assert_eq!(
        policy.decide(&agent_key(&reader, 0), &reader),
        ReuseDecision::Run
    );
}

#[test]
fn failed_agent_reruns_without_repeating_successful_read_only_agents() {
    let specs = vec![(AgentSpec::new("a"), true), (AgentSpec::new("b"), false)];
    let mut policy = ReusePolicy::from_journal(&history(&specs, &[1, 0])).unwrap();
    assert!(matches!(
        policy.decide(&agent_key(&specs[1].0, 0), &specs[1].0),
        ReuseDecision::Run
    ));
    assert!(matches!(
        policy.decide(&agent_key(&specs[0].0, 0), &specs[0].0),
        ReuseDecision::Reuse(_)
    ));
}

#[test]
fn changed_result_propagates_only_to_dependents() {
    let specs = vec![
        (AgentSpec::new("independent"), true),
        (AgentSpec::new("review old-result"), true),
    ];
    let mut policy = ReusePolicy::from_journal(&history(&specs, &[0, 1])).unwrap();
    let changed = AgentSpec::new("review new-result");
    assert!(matches!(
        policy.decide(&agent_key(&changed, 0), &changed),
        ReuseDecision::Run
    ));
    assert!(matches!(
        policy.decide(&agent_key(&specs[0].0, 0), &specs[0].0),
        ReuseDecision::Reuse(_)
    ));
}

#[test]
fn write_agent_real_run_disables_later_write_reuse() {
    let mut first = AgentSpec::new("write first");
    first.sandbox = SandboxMode::WorkspaceWrite;
    let mut later = AgentSpec::new("write later");
    later.sandbox = SandboxMode::WorkspaceWrite;
    let mut policy = ReusePolicy::from_journal(&history(
        &[(first.clone(), false), (later.clone(), true)],
        &[1, 0],
    ))
    .unwrap();
    assert!(matches!(
        policy.decide(&agent_key(&first, 0), &first),
        ReuseDecision::Run
    ));
    assert!(matches!(
        policy.decide(&agent_key(&later, 0), &later),
        ReuseDecision::Run
    ));
}

#[test]
fn failed_shared_write_agent_trips_reuse_write_barrier() {
    let mut failed = AgentSpec::new("failed writer");
    failed.sandbox = SandboxMode::WorkspaceWrite;
    let mut cached = AgentSpec::new("previous writer");
    cached.sandbox = SandboxMode::WorkspaceWrite;
    let entries = history(&[(cached.clone(), true), (failed, false)], &[0, 1]);
    let mut policy = ReusePolicy::from_journal(&entries).unwrap();
    assert_eq!(
        policy.decide(&agent_key(&cached, 0), &cached),
        ReuseDecision::Run
    );
}

#[test]
fn missing_worktree_is_not_reused() {
    let mut spec = AgentSpec::new("tree");
    spec.isolation = Some(Isolation::Worktree);
    let mut entries = history(&[(spec.clone(), true)], &[0]);
    if let JournalEntry::AgentFinished {
        outcome: AgentOutcome::Completed { worktree, .. },
        ..
    } = &mut entries[1]
    {
        *worktree = Some(WorktreeInfo {
            base_commit: None,
            path: PathBuf::from("missing-tree"),
            snapshot: None,
            branch: "branch".into(),
            changed: true,
        });
    }
    let mut policy = ReusePolicy::from_journal(&entries).unwrap();
    assert!(matches!(
        policy.decide(&agent_key(&spec, 0), &spec),
        ReuseDecision::Run
    ));
}

#[test]
fn worktree_reuse_requires_the_injected_state_verifier() {
    struct Unchanged;
    impl crate::WorktreeVerifier for Unchanged {
        fn unchanged(&self, worktree: &WorktreeInfo) -> bool {
            worktree.path == std::path::Path::new("verified-tree")
        }
    }
    let mut spec = AgentSpec::new("tree");
    spec.isolation = Some(Isolation::Worktree);
    spec.sandbox = SandboxMode::WorkspaceWrite;
    let mut entries = history(&[(spec.clone(), true)], &[0]);
    if let JournalEntry::AgentFinished {
        outcome: AgentOutcome::Completed { worktree, .. },
        ..
    } = &mut entries[1]
    {
        *worktree = Some(WorktreeInfo {
            base_commit: None,
            path: PathBuf::from("verified-tree"),
            snapshot: None,
            branch: "branch".into(),
            changed: true,
        });
    }
    let mut policy = ReusePolicy::from_journal(&entries)
        .unwrap()
        .with_verifier(Arc::new(Unchanged));
    assert!(matches!(
        policy.decide(&agent_key(&spec, 0), &spec),
        ReuseDecision::Reuse(_)
    ));
}

#[test]
fn interrupted_shared_write_invalidates_old_write_cache_even_if_removed_from_script() {
    let mut cached = AgentSpec::new("cached write");
    cached.sandbox = SandboxMode::WorkspaceWrite;
    let mut entries = history(&[(cached.clone(), true)], &[0]);
    let mut partial = AgentSpec::new("removed partial write");
    partial.sandbox = SandboxMode::WorkspaceWrite;
    entries.push(JournalEntry::AgentStarted {
        seq: 3,
        agent_id: "agent-2".into(),
        key: agent_key(&partial, 0),
        sandbox: partial.sandbox,
        isolated: false,
        phase: None,
    });
    let mut policy = ReusePolicy::from_journal(&entries).unwrap();
    assert!(matches!(
        policy.decide(&agent_key(&cached, 0), &cached),
        ReuseDecision::Run
    ));
}

#[test]
fn no_journal_is_nothing_to_resume() {
    assert!(
        ReusePolicy::from_journal(&[])
            .unwrap_err()
            .contains("nothing to resume")
    );
}

#[tokio::test]
async fn fake_workflow_persists_and_resumes_with_all_cache_hits() {
    let temp = tempfile::tempdir().unwrap();
    let dir = RunDir::create(temp.path(), "run-1").unwrap();
    let script=parse_script("export const meta={name:'resume',description:'Test'};return await parallel([()=>agent('A'),()=>agent('B')]);").unwrap();
    let plan = |text: &str| FakePlan {
        delay: Duration::ZERO,
        events: vec![AgentEvent::Tokens {
            usage: wf_core::TokenUsage::from_counts(1, 0),
        }],
        outcome: AgentOutcome::Completed {
            text: text.into(),
            value: None,
            worktree: None,
        },
    };
    let sink = Arc::new(RunSink::acquire(&dir).unwrap());
    let scheduler = Arc::new(
        Scheduler::new(
            Arc::new(FakeBackend::new(vec![plan("A"), plan("B")])),
            Limits::default(),
            Some(2),
        )
        .unwrap()
        .with_sink(sink.clone()),
    );
    let input = RunInput {
        root_identity: None,
        script,
        args: Value::Null,
        budget_total: Some(2),
        limits: Limits::default(),
    };
    let first = run_workflow(input.clone(), scheduler.clone()).await;
    assert_eq!(first.status, RunStatus::Completed);
    assert_eq!(first.result, json!(["A", "B"]));
    assert_eq!(scheduler.spent(), 2);
    drop(scheduler);
    drop(sink);
    let entries = read_journal(dir.journal_path()).unwrap();
    let policy = ReusePolicy::from_journal(&entries).unwrap();
    let backend = Arc::new(FakeBackend::new(vec![]));
    let sink = Arc::new(RunSink::acquire(&dir).unwrap());
    let scheduler = Arc::new(
        Scheduler::new(backend.clone(), Limits::default(), Some(2))
            .unwrap()
            .with_sink(sink)
            .with_reuse(policy)
            .unwrap(),
    );
    let second = run_workflow(input, scheduler.clone()).await;
    assert_eq!(second, first);
    assert_eq!(scheduler.spent(), 2);
    assert_eq!(backend.requests().unwrap(), [] as [AgentSpec; 0]);
}

#[test]
fn budget_accumulates_across_resume() {
    let spec = AgentSpec::new("a");
    let policy = ReusePolicy::from_journal(&history(&[(spec, true)], &[0])).unwrap();
    assert_eq!(policy.spent(), 3);
}

#[tokio::test]
async fn interrupted_usage_survives_multiple_resumes_without_double_counting() {
    use wf_core::{EventSink, RunEvent};
    let temp = tempfile::tempdir().unwrap();
    let dir = RunDir::create(temp.path(), "interrupted").unwrap();
    let spec = AgentSpec::new("unfinished");
    let mut entries = history(&[(AgentSpec::new("done"), true)], &[0]);
    entries.push(JournalEntry::AgentStarted {
        seq: 3,
        agent_id: "agent-2".into(),
        key: agent_key(&spec, 0),
        sandbox: spec.sandbox,
        isolated: false,
        phase: None,
    });
    let mut journal = wf_store::Journal::open(dir.journal_path()).unwrap();
    for entry in &entries {
        journal.append(entry).unwrap();
    }
    drop(journal);
    let sink = RunSink::acquire(&dir).unwrap();
    for id in ["agent-1", "agent-2"] {
        sink.emit(&RunEvent::AgentUpdate {
            id: id.into(),
            event: AgentEvent::Tokens {
                usage: wf_core::TokenUsage::from_counts(5, 2),
            },
        })
        .unwrap();
    }
    drop(sink);
    // The finished agent's journal total (3) is authoritative; only unfinished
    // usage (7) must be recovered from events, on every subsequent resume.
    for _ in 0..2 {
        let _sink = RunSink::acquire(&dir).unwrap();
        let policy = ReusePolicy::from_journal_and_events(
            &read_journal(dir.journal_path()).unwrap(),
            &wf_store::read_events(&dir).unwrap(),
        )
        .unwrap();
        assert_eq!(policy.spent(), 10);
        let backend = Arc::new(FakeBackend::new(vec![]));
        let scheduler = Scheduler::new(backend.clone(), Limits::default(), Some(10))
            .unwrap()
            .with_reuse(policy)
            .unwrap();
        assert!(scheduler.start_agent(spec.clone()).await.is_err());
        assert_eq!(backend.requests().unwrap(), [] as [AgentSpec; 0]);
    }
}

proptest::proptest! {
    #[test]
    fn reuse_respects_arbitrary_completion_orders_and_write_barriers(rows in proptest::collection::vec((proptest::bool::ANY,proptest::bool::ANY,proptest::bool::ANY,proptest::num::u8::ANY),1..20)){
        let specs:Vec<_>=rows.iter().enumerate().map(|(i,(write,success,_,_))|{let mut spec=AgentSpec::new(format!("task-{i}"));if *write{spec.sandbox=SandboxMode::WorkspaceWrite;}(spec,*success)}).collect();
        let mut order:Vec<_>=(0..rows.len()).collect();order.sort_by_key(|i|rows[*i].3);
        let mut policy=ReusePolicy::from_journal(&history(&specs,&order)).unwrap();
        let mut writing_started=rows.iter().any(|(write,success,_,_)| *write && !*success);
        for &i in order.iter().rev(){
            let (write,success,changed,_)=rows[i];let mut spec=specs[i].0.clone();if write&&changed{spec.prompt.push_str(" changed");}
            let reused=matches!(policy.decide(&agent_key(&spec,0),&spec),ReuseDecision::Reuse(_));
            if write{if writing_started||!success||changed{proptest::prop_assert!(!reused);writing_started=true;}else{proptest::prop_assert!(reused);}}
            else{proptest::prop_assert_eq!(reused,success && !writing_started);}
        }
    }
}

#[test]
fn shared_write_invalidates_subsequent_read_only_agents_on_resume() {
    let before = AgentSpec::new("before write");
    let after = AgentSpec::new("after write");
    let mut interrupted = AgentSpec::new("interrupted writer");
    interrupted.sandbox = SandboxMode::WorkspaceWrite;
    let mut entries = history(&[(before.clone(), true)], &[0]);
    for (seq, id, spec) in [(3, "agent-2", &interrupted), (4, "agent-3", &after)] {
        entries.push(JournalEntry::AgentStarted {
            seq,
            agent_id: id.into(),
            key: agent_key(spec, 0),
            sandbox: spec.sandbox,
            isolated: false,
            phase: None,
        });
    }
    entries.push(JournalEntry::AgentFinished {
        seq: 5,
        agent_id: "agent-3".into(),
        outcome: AgentOutcome::Completed {
            text: "after".into(),
            value: None,
            worktree: None,
        },
        tokens: 0,
        usage: None,
    });
    let mut policy = ReusePolicy::from_journal(&entries).unwrap();
    assert!(matches!(
        policy.decide(&agent_key(&before, 0), &before),
        ReuseDecision::Reuse(_)
    ));
    assert_eq!(
        policy.decide(&agent_key(&after, 0), &after),
        ReuseDecision::Run
    );
}
