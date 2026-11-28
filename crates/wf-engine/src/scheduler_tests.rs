use crate::{EngineHost, RunInput, Scheduler, parse_script, run_workflow};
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
async fn sink_failure_cannot_be_caught_by_script_or_parallel() {
    struct Failure;
    impl crate::EventSink for Failure {
        fn emit(&self, event: &RunEvent) -> Result<(), String> {
            if matches!(event, RunEvent::AgentFinished { .. }) {
                return Err("injected storage failure".into());
            }
            Ok(())
        }
    }
    for script in [
        "try { await agent('one'); } catch {} return 42;",
        "await parallel([() => agent('one')]); return 42;",
    ] {
        let backend = Arc::new(FakeBackend::new(vec![completed("done")]));
        let scheduler = Scheduler::new(backend, Limits::default(), None)
            .unwrap()
            .with_sink(Arc::new(Failure));
        let output = run_workflow(
            RunInput {
                root_identity: None,
                script: parse_script(&format!(
                    "export const meta={{name:'fault',description:'test'}}; {script}"
                ))
                .unwrap(),
                args: Value::Null,
                budget_total: None,
                limits: Limits::default(),
            },
            Arc::new(scheduler),
        )
        .await;
        assert!(
            matches!(output.status, crate::RunStatus::Failed { message } if message == "injected storage failure")
        );
    }
}

#[tokio::test(start_paused = true)]
async fn schema_and_retryable_retries_respect_exhausted_budget() {
    for (schema, outcome) in [
        (
            Some(json!({"type":"object"})),
            completed("not JSON").outcome,
        ),
        (
            None,
            AgentOutcome::Failed {
                reason: "retry".into(),
                kind: wf_core::FailureKind::Generic,
                retryable: true,
            },
        ),
    ] {
        let mut plan = completed("unused");
        plan.outcome = outcome;
        plan.events.push(AgentEvent::Tokens {
            usage: wf_core::TokenUsage::from_counts(5, 1),
        });
        let (scheduler, backend) = setup(
            vec![plan, completed("unexpected retry")],
            Limits::default(),
            Some(5),
        );
        let mut spec = AgentSpec::new("one attempt only");
        spec.schema = schema;
        assert_eq!(scheduler.start_agent(spec).await.unwrap(), Value::Null);
        assert_eq!(backend.requests().unwrap().len(), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn attempt_drains_tokens_and_waits_for_backend_cleanup_on_restart_and_timeout() {
    use std::sync::atomic::{AtomicBool, Ordering};
    #[derive(Default)]
    struct CleanupBackend {
        started: tokio::sync::Notify,
        first: AtomicBool,
        cleaned: AtomicBool,
    }
    impl wf_core::AgentBackend for CleanupBackend {
        fn run(
            &self,
            _: AgentSpec,
            events: tokio::sync::mpsc::Sender<AgentEvent>,
            cancel: tokio_util::sync::CancellationToken,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = AgentOutcome> + Send + '_>>
        {
            Box::pin(async move {
                if self.first.swap(true, Ordering::SeqCst) {
                    assert!(self.cleaned.load(Ordering::SeqCst));
                    return completed("retry completed").outcome;
                }
                self.started.notify_one();
                cancel.cancelled().await;
                tokio::time::sleep(Duration::from_millis(50)).await;
                for _ in 0..70 {
                    events
                        .send(AgentEvent::Tokens {
                            usage: wf_core::TokenUsage::from_counts(1, 1),
                        })
                        .await
                        .unwrap();
                }
                self.cleaned.store(true, Ordering::SeqCst);
                AgentOutcome::Stopped
            })
        }
    }
    for restart in [true, false] {
        let backend = Arc::new(CleanupBackend::default());
        let scheduler = Arc::new(Scheduler::new(backend.clone(), Limits::default(), None).unwrap());
        let task = tokio::spawn({
            let scheduler = scheduler.clone();
            async move {
                let mut spec = AgentSpec::new("cleanup");
                spec.stall_ms = Some(1_000);
                scheduler.start_agent(spec).await.unwrap()
            }
        });
        backend.started.notified().await;
        if restart {
            scheduler.restart_agent("agent-1").unwrap();
        }
        assert_eq!(task.await.unwrap(), json!("retry completed"));
        assert_eq!(scheduler.spent(), 140);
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
            kind: wf_core::FailureKind::Generic,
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
        usage: wf_core::TokenUsage::from_counts(7, 5),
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
        usage: wf_core::TokenUsage::from_counts(2, 0),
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
            base_commit: None,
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

async fn run_v2(
    body: &str,
    backend: Arc<FakeBackend>,
    budget: Option<u64>,
) -> (crate::RunOutput, Arc<Scheduler>) {
    let limits = Limits {
        max_concurrent: 4,
        ..Limits::default()
    };
    let scheduler = Arc::new(Scheduler::new(backend, limits.clone(), budget).unwrap());
    let script = parse_script(&format!(
        "export const meta={{name:'v2',description:'fixture'}};{body}"
    ))
    .unwrap();
    let output = run_workflow(
        RunInput {
            root_identity: None,
            script,
            args: Value::Null,
            budget_total: budget,
            limits,
        },
        scheduler.clone(),
    )
    .await;
    (output, scheduler)
}

#[tokio::test(start_paused = true)]
async fn parallel_local_concurrency_caps_inflight_below_global_limit() {
    let mut plan = completed("done");
    plan.delay = Duration::from_millis(100);
    let backend = Arc::new(FakeBackend::new(vec![plan; 4]));
    let (out, _) = run_v2(
        "return await parallel([1,2,3,4].map(i=>()=>agent(String(i))), {concurrency:2});",
        backend.clone(),
        None,
    )
    .await;
    assert_eq!(out.result, json!(["done", "done", "done", "done"]));
    assert_eq!(backend.max_active(), 2);
}

#[tokio::test(start_paused = true)]
async fn race_returns_first_winner_and_cancels_losers() {
    let mut slow = completed("slow");
    slow.delay = Duration::from_secs(20);
    let mut fast = completed("fast");
    fast.delay = Duration::from_millis(10);
    let backend = Arc::new(FakeBackend::new(vec![slow, fast]));
    let (out, scheduler) = run_v2("return await race([async()=>{await agent('slow');await agent('loser follow-up');return 'slow'},()=>agent('fast')]);", backend.clone(), None).await;
    assert_eq!(out.result, "fast");
    assert_eq!(backend.active(), 0);
    assert_eq!(backend.requests().unwrap().len(), 2);
    assert!(scheduler.events().unwrap().iter().any(|event| matches!(
        event,
        RunEvent::AgentFinished {
            outcome: AgentOutcome::Stopped,
            ..
        }
    )));
}

#[tokio::test(start_paused = true)]
async fn scoped_race_agent_cancels_after_an_initial_await() {
    let mut fast = completed("fast");
    fast.delay = Duration::from_millis(10);
    let mut slow = completed("slow");
    slow.delay = Duration::from_secs(20);
    let backend = Arc::new(FakeBackend::new(vec![fast, slow]));
    let (out, _) = run_v2(
        "return await race([async ({agent}) => {await Promise.resolve(); return await agent('slow')}, () => agent('fast')]);",
        backend.clone(),
        None,
    ).await;
    assert_eq!(out.result, "fast");
    assert_eq!(backend.active(), 0);
    assert_eq!(backend.requests().unwrap().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn agent_wall_timeout_ms_stops_active_agent_despite_heartbeats() {
    let mut plan = completed("late");
    plan.delay = Duration::from_secs(9);
    plan.events = vec![AgentEvent::Heartbeat; 3];
    let backend = Arc::new(FakeBackend::new(vec![plan]));
    let (out, _) = run_v2(
        "return await agent.try('one', {stallMs:10000,timeoutMs:1000});",
        backend.clone(),
        None,
    )
    .await;
    assert_eq!(out.result["ok"], false);
    assert_eq!(out.result["reason"], "timeout");
    assert_eq!(out.result["agentId"], "agent-1");
    assert_eq!(backend.requests().unwrap().len(), 1);
    assert_eq!(backend.active(), 0);
}

#[tokio::test(start_paused = true)]
async fn agent_try_distinguishes_schema_budget_and_stopped() {
    let mut used = completed("first");
    used.events.push(AgentEvent::Tokens {
        usage: wf_core::TokenUsage::from_counts(2, 3),
    });
    let backend = Arc::new(FakeBackend::new(vec![used]));
    let (out, _) = run_v2("const first=await agent.try('first');return [first,await agent.try('budget'),await agent.try('wrong',{schema:{type:'bad'}}),await agent.try('denied',{sandbox:'workspace-write'})];", backend.clone(), Some(5)).await;
    assert_eq!(out.result[0]["ok"], true);
    assert_eq!(out.result[0]["tokens"], 5);
    assert_eq!(out.result[1]["reason"], "budget");
    assert_eq!(out.result[2]["reason"], "schema");
    assert_eq!(out.result[3]["reason"], "sandbox");
    assert_eq!(backend.requests().unwrap().len(), 1);
    let mut plan = completed("unused");
    plan.outcome = AgentOutcome::Stopped;
    let (out, _) = run_v2(
        "return await agent.try('stopped');",
        Arc::new(FakeBackend::new(vec![plan])),
        None,
    )
    .await;
    assert_eq!(out.result["reason"], "stopped");
}

#[derive(Default)]
struct ConversationalBackend {
    opened: std::sync::atomic::AtomicUsize,
    closed: Arc<std::sync::atomic::AtomicUsize>,
    prompts: Arc<std::sync::Mutex<Vec<String>>>,
    direct: std::sync::atomic::AtomicUsize,
}

struct Conversation {
    closed: Arc<std::sync::atomic::AtomicUsize>,
    prompts: Arc<std::sync::Mutex<Vec<String>>>,
}

impl wf_core::AgentSession for Conversation {
    fn send(
        &self,
        turn: wf_core::AgentTurn,
        events: tokio::sync::mpsc::Sender<AgentEvent>,
        _cancel: tokio_util::sync::CancellationToken,
    ) -> wf_core::BackendFuture<'_, AgentOutcome> {
        Box::pin(async move {
            let prompt = turn.prompt;
            self.prompts.lock().unwrap().push(prompt.clone());
            events
                .send(AgentEvent::Tokens {
                    usage: wf_core::TokenUsage::from_counts(5, 2),
                })
                .await
                .unwrap();
            if prompt == "original task with unique text" {
                completed("wrong format").outcome
            } else if prompt.contains("JSON validation failed") {
                completed(r#"{"ok":true}"#).outcome
            } else {
                completed(&format!("answer for {prompt}")).outcome
            }
        })
    }

    fn close(&self) -> wf_core::BackendFuture<'_, Result<(), String>> {
        Box::pin(async {
            self.closed
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(())
        })
    }
}

impl wf_core::AgentBackend for ConversationalBackend {
    fn capabilities(&self) -> wf_core::BackendCapabilities {
        wf_core::BackendCapabilities {
            sessions: true,
            ..wf_core::BackendCapabilities::default()
        }
    }

    fn run(
        &self,
        _spec: AgentSpec,
        _events: tokio::sync::mpsc::Sender<AgentEvent>,
        _cancel: tokio_util::sync::CancellationToken,
    ) -> wf_core::BackendFuture<'_, AgentOutcome> {
        Box::pin(async {
            self.direct
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            completed(r#"{"ok":true}"#).outcome
        })
    }

    fn start_session(
        &self,
        _spec: AgentSpec,
        _cancel: tokio_util::sync::CancellationToken,
    ) -> wf_core::BackendFuture<'_, Result<Box<dyn wf_core::AgentSession>, String>> {
        Box::pin(async {
            self.opened
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(Box::new(Conversation {
                closed: self.closed.clone(),
                prompts: self.prompts.clone(),
            }) as Box<dyn wf_core::AgentSession>)
        })
    }
}

#[tokio::test]
async fn schema_retry_reuses_existing_thread_when_backend_supports_sessions() {
    use std::sync::atomic::Ordering::Relaxed;
    let backend = Arc::new(ConversationalBackend::default());
    let scheduler = Scheduler::new(backend.clone(), Limits::default(), None).unwrap();
    let mut request = AgentSpec::new("original task with unique text");
    request.schema = Some(json!({"type":"object","required":["ok"]}));
    assert_eq!(
        scheduler.start_agent(request).await.unwrap(),
        json!({"ok":true})
    );
    assert_eq!(backend.opened.load(Relaxed), 1);
    assert_eq!(backend.closed.load(Relaxed), 1);
    assert_eq!(backend.direct.load(Relaxed), 0);
    assert_eq!(scheduler.spent(), 14);
    let prompts = backend.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 2);
    assert_eq!(prompts[0], "original task with unique text");
    assert!(prompts[1].contains("JSON validation failed"));
    assert!(!prompts[1].contains("original task with unique text"));
}

#[tokio::test]
async fn schema_retry_falls_back_to_fresh_prompt_on_exec_backend() {
    let (scheduler, backend) = setup(
        vec![completed("wrong format"), completed(r#"{"ok":true}"#)],
        Limits::default(),
        None,
    );
    let mut request = AgentSpec::new("original task with unique text");
    request.schema = Some(json!({"type":"object","required":["ok"]}));
    assert_eq!(
        scheduler.start_agent(request).await.unwrap(),
        json!({"ok":true})
    );
    let requests = backend.requests().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[1]
            .prompt
            .contains("original task with unique text")
    );
    assert!(requests[1].prompt.contains("JSON validation failed"));
}

#[tokio::test]
async fn unclosed_agent_sessions_are_closed_when_script_finishes_or_fails() {
    use std::sync::atomic::Ordering::Relaxed;
    for ending in ["return result;", "throw new Error('expected failure');"] {
        let backend = Arc::new(ConversationalBackend::default());
        let limits = Limits {
            max_concurrent: 1,
            ..Limits::default()
        };
        let scheduler = Arc::new(Scheduler::new(backend.clone(), limits.clone(), None).unwrap());
        let source = format!(
            "export const meta = {{name:'session cleanup',description:'test'}};
            const session = await agent.session({{label:'conversation'}});
            await session.send('first');
            await agent('other work while the session is idle');
            const result = await session.send('second'); {ending}"
        );
        let result = run_workflow(
            RunInput {
                root_identity: None,
                script: parse_script(&source).unwrap(),
                args: Value::Null,
                budget_total: None,
                limits,
            },
            scheduler,
        )
        .await;
        assert_eq!(backend.opened.load(Relaxed), 1, "{:?}", result.status);
        assert_eq!(backend.closed.load(Relaxed), 1);
        assert_eq!(backend.direct.load(Relaxed), 1);
        assert_eq!(*backend.prompts.lock().unwrap(), ["first", "second"]);
        if ending.starts_with("return") {
            assert_eq!(result.result, json!("answer for second"));
        } else {
            assert!(
                matches!(result.status, crate::RunStatus::Failed { message } if message.contains("expected failure"))
            );
        }
    }
}

#[tokio::test]
async fn agent_session_runs_multiturn_and_replays_from_journal_on_resume() {
    use std::sync::atomic::Ordering::Relaxed;
    let root = tempfile::tempdir().unwrap();
    let dir = wf_store::RunDir::create(root.path(), "session-replay").unwrap();
    let limits = Limits::default();
    let input = RunInput {
        root_identity: None,
        script: parse_script(
            "export const meta={name:'session replay',description:'test'};
            const conversation = await agent.session();
            const first = await conversation.send('first');
            const second = await conversation.send('second');
            const third = args.extend ? await conversation.send('third') : null;
            await conversation.close();
            return [first, second, third];",
        )
        .unwrap(),
        args: json!({"extend":false}),
        budget_total: Some(21),
        limits: limits.clone(),
    };
    let backend = Arc::new(ConversationalBackend::default());
    let sink = Arc::new(wf_store::RunSink::acquire(&dir).unwrap());
    let scheduler = Arc::new(
        Scheduler::new(backend.clone(), limits.clone(), Some(21))
            .unwrap()
            .with_sink(sink.clone()),
    );
    let first = run_workflow(input.clone(), scheduler.clone()).await;
    assert_eq!(
        first.result,
        json!(["answer for first", "answer for second", null])
    );
    assert_eq!(scheduler.spent(), 14);
    assert_eq!(backend.opened.load(Relaxed), 1);
    assert_eq!(backend.closed.load(Relaxed), 1);
    drop(scheduler);
    drop(sink);
    let entries = wf_store::read_journal(dir.journal_path()).unwrap();
    let policy = crate::ReusePolicy::from_journal(&entries).unwrap();
    let resumed_backend = Arc::new(ConversationalBackend::default());
    let resume = |backend, policy| {
        Arc::new(
            Scheduler::new(backend, limits.clone(), Some(21))
                .unwrap()
                .with_reuse(policy)
                .unwrap(),
        )
    };
    let replay = resume(resumed_backend.clone(), policy);
    assert_eq!(run_workflow(input.clone(), replay.clone()).await, first);
    assert_eq!(replay.spent(), 14);
    assert_eq!(resumed_backend.opened.load(Relaxed), 0);

    let appended_backend = Arc::new(ConversationalBackend::default());
    let partial = resume(
        appended_backend.clone(),
        crate::ReusePolicy::from_journal(&entries).unwrap(),
    );
    let output = run_workflow(
        RunInput {
            root_identity: None,
            args: json!({"extend":true}),
            ..input
        },
        partial.clone(),
    )
    .await;
    assert_eq!(output.status, crate::RunStatus::Completed);
    assert_eq!(
        &output.result.as_array().unwrap()[..2],
        &first.result.as_array().unwrap()[..2]
    );
    assert_eq!(partial.spent(), 21);
    assert_eq!(appended_backend.opened.load(Relaxed), 1);
    assert_eq!(appended_backend.closed.load(Relaxed), 1);
    let sends = appended_backend.prompts.lock().unwrap();
    assert_eq!(sends.len(), 1);
    assert!(sends[0].contains(r#"{"prompt":"first","reply":"answer for first"}"#));
    assert!(sends[0].contains(r#"{"prompt":"second","reply":"answer for second"}"#));
    assert!(sends[0].ends_with("Next user message:\nthird"));
}

#[tokio::test(start_paused = true)]
async fn approval_wait_does_not_trigger_agent_stall_timeout() {
    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;
    struct Waiting;
    impl wf_core::AgentBackend for Waiting {
        fn run(
            &self,
            _spec: AgentSpec,
            tx: mpsc::Sender<AgentEvent>,
            cancel: CancellationToken,
        ) -> wf_core::BackendFuture<'_, AgentOutcome> {
            Box::pin(async move {
                tx.send(AgentEvent::ApprovalWait { pending: true })
                    .await
                    .unwrap();
                tokio::select! {
                    () = cancel.cancelled() => return AgentOutcome::Stopped,
                    () = tokio::time::sleep(Duration::from_secs(4)) => {}
                }
                tx.send(AgentEvent::ApprovalWait { pending: false })
                    .await
                    .unwrap();
                tokio::time::sleep(Duration::from_millis(800)).await;
                completed("approved").outcome
            })
        }
    }
    let mut spec = AgentSpec::new("approval fixture");
    spec.stall_ms = Some(1000);
    let scheduler = Scheduler::new(Arc::new(Waiting), Limits::default(), None).unwrap();
    let output = scheduler.start_agent(spec).await.unwrap();
    assert_eq!(output, json!("approved"));
}
