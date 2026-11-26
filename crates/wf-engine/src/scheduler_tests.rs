use crate::{EngineHost, Scheduler};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use wf_core::{
    AgentEvent, AgentOutcome, AgentSpec, Limits, RunEvent,
    fake::{FakeBackend, FakePlan},
};

fn completed(text: &str) -> FakePlan {
    FakePlan {
        delay: Duration::ZERO,
        events: vec![],
        outcome: AgentOutcome::Completed {
            text: text.into(),
            value: None,
            worktree: None,
        },
    }
}

#[tokio::test]
async fn huge_or_zero_stall_ms_is_rejected_without_panic() {
    let (scheduler, backend) = setup(vec![completed("unused")], Limits::default(), None);
    for stall_ms in [0, u64::MAX] {
        let mut spec = AgentSpec::new("validated before launch");
        spec.stall_ms = Some(stall_ms);
        assert!(
            scheduler
                .start_agent(spec)
                .await
                .unwrap_err()
                .contains("stallMs")
        );
    }
    assert_eq!(backend.requests().unwrap(), []);
}

#[tokio::test(start_paused = true)]
async fn activity_resets_stall_timer() {
    struct Paced;
    impl wf_core::AgentBackend for Paced {
        fn run(
            &self,
            _spec: AgentSpec,
            events: tokio::sync::mpsc::Sender<AgentEvent>,
            _cancel: tokio_util::sync::CancellationToken,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = AgentOutcome> + Send + '_>>
        {
            Box::pin(async move {
                for _ in 0..3 {
                    tokio::time::sleep(Duration::from_millis(600)).await;
                    events
                        .send(AgentEvent::Activity {
                            kind: wf_core::ActivityKind::Reasoning,
                            text: "working".into(),
                            truncated: false,
                        })
                        .await
                        .unwrap();
                }
                tokio::time::sleep(Duration::from_millis(600)).await;
                AgentOutcome::Completed {
                    text: "OK".into(),
                    value: None,
                    worktree: None,
                }
            })
        }
    }
    let scheduler = Scheduler::new(Arc::new(Paced), Limits::default(), None).unwrap();
    let mut spec = AgentSpec::new("paced");
    spec.stall_ms = Some(1_000);
    assert_eq!(scheduler.start_agent(spec).await.unwrap(), json!("OK"));
    assert!(
        !scheduler
            .events()
            .unwrap()
            .iter()
            .any(|event| matches!(event, RunEvent::Retry { .. }))
    );
}
fn setup(
    plans: Vec<FakePlan>,
    limits: Limits,
    budget: Option<u64>,
) -> (Arc<Scheduler>, Arc<FakeBackend>) {
    let backend = Arc::new(FakeBackend::new(plans));
    (
        Arc::new(Scheduler::new(backend.clone(), limits, budget).unwrap()),
        backend,
    )
}

#[tokio::test]
async fn model_defaults_are_sampled_once_and_recorded_for_each_agent() {
    struct Hints(std::sync::atomic::AtomicUsize);
    impl wf_core::AgentBackend for Hints {
        fn model_defaults(&self) -> Option<wf_core::ModelDefaults> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Some(wf_core::ModelDefaults {
                model: Some("hint".into()),
                effort: None,
            })
        }
        fn run(
            &self,
            _spec: AgentSpec,
            _events: tokio::sync::mpsc::Sender<AgentEvent>,
            _cancel: tokio_util::sync::CancellationToken,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = AgentOutcome> + Send + '_>>
        {
            Box::pin(async {
                AgentOutcome::Completed {
                    text: "OK".into(),
                    value: None,
                    worktree: None,
                }
            })
        }
    }
    let backend = Arc::new(Hints(std::sync::atomic::AtomicUsize::new(0)));
    let scheduler = Scheduler::new(backend.clone(), Limits::default(), None).unwrap();
    for prompt in ["one", "two"] {
        scheduler.start_agent(AgentSpec::new(prompt)).await.unwrap();
    }
    assert_eq!(backend.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    let events = scheduler.events().unwrap();
    assert_eq!(events.iter().filter(|e|matches!(e,RunEvent::AgentStarted {defaults:Some(d),..} if d.model.as_deref()==Some("hint"))).count(),2);
}

#[tokio::test(start_paused = true)]
async fn never_exceeds_max_concurrent() {
    let mut plan = completed("OK");
    plan.delay = Duration::from_secs(2);
    let (scheduler, backend) = setup(
        vec![plan; 8],
        Limits {
            max_concurrent: 2,
            ..Limits::default()
        },
        None,
    );
    let mut tasks = vec![];
    for i in 0..8 {
        let s = scheduler.clone();
        tasks.push(tokio::spawn(async move {
            s.start_agent(AgentSpec::new(i.to_string())).await
        }));
    }
    for task in tasks {
        assert_eq!(task.await.unwrap().unwrap(), json!("OK"));
    }
    assert_eq!(backend.max_active(), 2);
}

#[tokio::test(start_paused = true)]
async fn retries_retryable_failures_then_gives_null() {
    let fail = FakePlan {
        delay: Duration::ZERO,
        events: vec![],
        outcome: AgentOutcome::Failed {
            reason: "rate limit".into(),
            retryable: true,
        },
    };
    let (s, b) = setup(vec![fail; 3], Limits::default(), None);
    assert_eq!(
        s.start_agent(AgentSpec::new("review")).await.unwrap(),
        Value::Null
    );
    assert_eq!(b.requests().unwrap().len(), 3);
}

#[tokio::test(start_paused = true)]
async fn stall_restarts_then_gives_null() {
    let mut plan = completed("late");
    plan.delay = Duration::from_secs(3600);
    let (s, b) = setup(vec![plan; 3], Limits::default(), None);
    let mut spec = AgentSpec::new("stall");
    spec.stall_ms = Some(1_000);
    assert_eq!(s.start_agent(spec).await.unwrap(), Value::Null);
    assert_eq!(b.requests().unwrap().len(), 3);
    assert_eq!(b.active(), 0);
}

#[tokio::test(start_paused = true)]
async fn invalid_schema_output_retries_with_error_in_prompt() {
    let (s, b) = setup(
        vec![completed("{}"), completed(r#"{"ok":true}"#)],
        Limits::default(),
        None,
    );
    let mut spec = AgentSpec::new("review");
    spec.schema =
        Some(json!({"type":"object","required":["ok"],"properties":{"ok":{"type":"boolean"}}}));
    assert_eq!(
        s.start_agent(spec.clone()).await.unwrap(),
        json!({"ok":true})
    );
    assert!(b.requests().unwrap()[1].prompt.contains("validation"));
    let (s, b) = setup(vec![completed("{}"); 4], Limits::default(), None);
    assert_eq!(s.start_agent(spec).await.unwrap(), Value::Null);
    assert_eq!(b.requests().unwrap().len(), 4);
}

#[tokio::test(start_paused = true)]
async fn pause_blocks_new_agents_and_lets_active_finish() {
    let mut plan = completed("OK");
    plan.delay = Duration::from_secs(1);
    let (s, b) = setup(
        vec![plan; 2],
        Limits {
            max_concurrent: 1,
            ..Limits::default()
        },
        None,
    );
    let first = {
        let s = s.clone();
        tokio::spawn(async move { s.start_agent(AgentSpec::new("first")).await })
    };
    tokio::task::yield_now().await;
    assert_eq!(b.active(), 1);
    s.pause();
    let second = {
        let s = s.clone();
        tokio::spawn(async move { s.start_agent(AgentSpec::new("second")).await })
    };
    first.await.unwrap().unwrap();
    assert_eq!(b.requests().unwrap().len(), 1);
    s.continue_run();
    assert_eq!(second.await.unwrap().unwrap(), json!("OK"));
}

#[tokio::test(start_paused = true)]
async fn stop_cancels_all_agents() {
    let mut plan = completed("late");
    plan.delay = Duration::from_secs(3600);
    let (s, b) = setup(vec![plan; 2], Limits::default(), None);
    let task = {
        let s = s.clone();
        tokio::spawn(async move { s.start_agent(AgentSpec::new("wait")).await })
    };
    tokio::task::yield_now().await;
    s.stop();
    assert_eq!(task.await.unwrap().unwrap(), Value::Null);
    assert_eq!(b.active(), 0);
}

#[tokio::test(start_paused = true)]
async fn agent_limit_throws_and_warning_is_logged_once() {
    let (s, _) = setup(
        vec![completed("OK"); 3],
        Limits {
            max_agents: 3,
            large_warning: 1,
            ..Limits::default()
        },
        None,
    );
    for _ in 0..3 {
        s.start_agent(AgentSpec::new("review")).await.unwrap();
    }
    assert!(
        s.start_agent(AgentSpec::new("fourth"))
            .await
            .unwrap_err()
            .contains("agent limit")
    );
    let warnings = s
        .events()
        .unwrap()
        .into_iter()
        .filter(|e| matches!(e,RunEvent::Limit{message} if message.contains("large workflow")))
        .count();
    assert_eq!(warnings, 1);
}

#[tokio::test(start_paused = true)]
async fn budget_exceeded_throws_on_next_agent() {
    let mut plan = completed("OK");
    plan.events.push(AgentEvent::Tokens {
        input: 7,
        output: 5,
    });
    let (s, b) = setup(vec![plan; 2], Limits::default(), Some(10));
    s.start_agent(AgentSpec::new("first")).await.unwrap();
    assert_eq!(s.spent(), 12);
    assert!(
        s.start_agent(AgentSpec::new("second"))
            .await
            .unwrap_err()
            .contains("budget")
    );
    assert_eq!(b.requests().unwrap().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn schema_cannot_fetch_remote_references() {
    let (s, b) = setup(vec![completed("OK")], Limits::default(), None);
    let mut spec = AgentSpec::new("review");
    spec.schema = Some(json!({"$ref":"https://example.invalid/schema"}));
    assert!(s.start_agent(spec).await.is_err());
    assert_eq!(b.requests().unwrap(), [] as [AgentSpec; 0]);
}

#[tokio::test(start_paused = true)]
async fn queued_agents_recheck_budget_before_launch() {
    let mut plan = completed("OK");
    plan.delay = Duration::from_secs(1);
    plan.events.push(AgentEvent::Tokens {
        input: 2,
        output: 0,
    });
    let (s, b) = setup(
        vec![plan; 2],
        Limits {
            max_concurrent: 1,
            ..Limits::default()
        },
        Some(1),
    );
    s.pause();
    let mut tasks = vec![];
    for _ in 0..2 {
        let s = s.clone();
        tasks.push(tokio::spawn(async move {
            s.start_agent(AgentSpec::new("queued")).await
        }));
    }
    tokio::task::yield_now().await;
    s.continue_run();
    let mut successes = 0;
    for task in tasks {
        if task.await.unwrap().is_ok() {
            successes += 1;
        }
    }
    assert_eq!(successes, 1);
    assert_eq!(b.requests().unwrap().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn schema_const_data_named_ref_is_not_a_reference() {
    let (s, _) = setup(
        vec![completed(r#"{"$ref":"literal-data"}"#)],
        Limits::default(),
        None,
    );
    let mut spec = AgentSpec::new("schema data");
    spec.schema = Some(json!({"const":{"$ref":"literal-data"}}));
    assert_eq!(
        s.start_agent(spec).await.unwrap(),
        json!({"$ref":"literal-data"})
    );
}

#[tokio::test]
async fn worktree_result_exposes_only_public_fields() {
    let mut plan = completed("done");
    if let AgentOutcome::Completed { worktree, .. } = &mut plan.outcome {
        *worktree = Some(wf_core::WorktreeInfo {
            path: "tree".into(),
            branch: "wf/test".into(),
            changed: true,
            snapshot: Some("internal-digest".into()),
        });
    }
    let (scheduler, _) = setup(vec![plan], Limits::default(), None);
    assert_eq!(
        scheduler.start_agent(AgentSpec::new("work")).await.unwrap(),
        json!({"result":"done","worktree":{"path":"tree","branch":"wf/test","changed":true}})
    );
}
