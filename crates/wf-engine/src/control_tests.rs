use crate::{ReuseDecision, ReusePolicy, Scheduler};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;
use wf_core::{
    AgentBackend, AgentEvent, AgentOutcome, AgentSpec, BackendFuture, ControlAudit, ControlCommand,
    EventSink, FailureKind, HostRead, Limits, ModelDefaults, RunEvent, SteerReceipt, SteerRequest,
    agent_key,
    fake::{FakeBackend, FakePlan},
};

#[derive(Default)]
struct Capture {
    events: Mutex<Vec<RunEvent>>,
    reads: Mutex<Vec<HostRead>>,
}

impl EventSink for Capture {
    fn emit(&self, event: &RunEvent) -> Result<(), String> {
        self.events.lock().unwrap().push(event.clone());
        Ok(())
    }

    fn record_host_read(&self, read: &HostRead) -> Result<(), String> {
        self.reads.lock().unwrap().push(read.clone());
        Ok(())
    }
}

struct SteerBackend {
    attempts: watch::Sender<usize>,
    messages: Mutex<Vec<String>>,
    delay_reply: bool,
    requests: Mutex<Vec<SteerRequest>>,
}

impl SteerBackend {
    fn new(attempts: watch::Sender<usize>, delay_reply: bool) -> Self {
        Self {
            attempts,
            messages: Mutex::new(Vec::new()),
            delay_reply,
            requests: Mutex::new(Vec::new()),
        }
    }
}

impl AgentBackend for SteerBackend {
    fn supports_steer(&self) -> bool {
        true
    }

    fn run(
        &self,
        _spec: AgentSpec,
        _events: mpsc::Sender<AgentEvent>,
        _cancel: CancellationToken,
    ) -> BackendFuture<'_, AgentOutcome> {
        Box::pin(async { AgentOutcome::Stopped })
    }

    fn run_controlled(
        &self,
        _spec: AgentSpec,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
        mut steering: mpsc::Receiver<SteerRequest>,
    ) -> BackendFuture<'_, AgentOutcome> {
        Box::pin(async move {
            let attempt = (*self.attempts.borrow()).saturating_add(1);
            self.attempts.send_replace(attempt);
            let _ = events
                .send(AgentEvent::Started {
                    session_id: None,
                    effective_model: None,
                    effective_effort: None,
                })
                .await;
            loop {
                tokio::select! {
                    () = cancel.cancelled() => return AgentOutcome::Stopped,
                    Some(request) = steering.recv() => {
                        if self.delay_reply {
                            self.requests.lock().unwrap().push(request);
                        } else {
                            self.messages.lock().unwrap().push(request.message);
                            let _ = request.reply.send(SteerReceipt::Accepted);
                        }
                    }
                }
            }
        })
    }
}

async fn wait_for_attempt(receiver: &mut watch::Receiver<usize>, expected: usize) {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if *receiver.borrow_and_update() >= expected {
                return;
            }
            receiver.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
}

async fn wait_for_activity(scheduler: &Scheduler) {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if scheduler
                .inspect_agent("agent-1", 1)
                .is_ok_and(|status| status.activity.as_deref() == Some("started"))
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // Exercise one continuous sequence of generations and receipts.
async fn steer_restart_generation_audit_and_redaction() -> Result<(), String> {
    let sink = Arc::new(Capture::default());
    let (attempts_tx, mut attempts_rx) = watch::channel(0);
    let backend = Arc::new(SteerBackend::new(attempts_tx, false));
    let scheduler =
        Arc::new(Scheduler::new(backend.clone(), Limits::default(), None)?.with_sink(sink.clone()));
    let task_scheduler = scheduler.clone();
    let task =
        tokio::spawn(async move { task_scheduler.start_agent(AgentSpec::new("initial")).await });
    wait_for_attempt(&mut attempts_rx, 1).await;
    wait_for_activity(&scheduler).await;

    let status = scheduler.inspect_agent("agent-1", 1)?;
    assert_eq!(status.generation, 1);
    assert_eq!(status.state, "running");
    assert!(status.can_steer);
    assert_eq!(status.activity.as_deref(), Some("started"));
    assert!(
        scheduler
            .inspect_agent("agent-1", 2)
            .unwrap_err()
            .contains("stale")
    );

    let secret = "secret steering instruction";
    let outcome = scheduler.steer_agent("agent-1", 1, secret.into()).await?;
    assert_eq!(outcome.receipt, SteerReceipt::Accepted);
    {
        let messages = backend.messages.lock().unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0], secret);
    }
    assert!(
        scheduler
            .steer_agent("agent-1", 1, String::new())
            .await
            .is_err()
    );

    let invalid = ModelDefaults {
        model: Some(" ".into()),
        effort: None,
    };
    assert!(
        scheduler
            .restart_agent_generation("agent-1", 1, invalid)
            .await
            .unwrap_err()
            .contains("model")
    );
    assert_eq!(scheduler.inspect_agent("agent-1", 1)?.generation, 1);

    let overrides = ModelDefaults {
        model: Some("override-model".into()),
        effort: Some("low".into()),
    };
    assert_eq!(
        scheduler
            .restart_agent_generation("agent-1", 1, overrides)
            .await?,
        2
    );
    wait_for_attempt(&mut attempts_rx, 2).await;
    let second = scheduler.inspect_agent("agent-1", 2)?;
    assert_eq!(second.generation, 2);
    assert!(second.can_steer);
    assert!(
        scheduler
            .inspect_agent("agent-1", 1)
            .unwrap_err()
            .contains("stale")
    );

    scheduler.stop_agent_generation("agent-1", 2).await?;
    assert!(
        scheduler
            .inspect_agent("agent-1", 2)
            .unwrap_err()
            .contains("not active")
    );
    let _ = task.await.unwrap()?;

    let audits = scheduler.control_audits()?;
    assert_eq!(audits.len(), 2);
    assert_eq!(audits[0].action, "steer");
    assert_eq!(audits[0].receipt, "accepted");
    assert!(audits[0].invalidates_reuse());
    let expected_hash = {
        use sha2::{Digest, Sha256};
        use std::fmt::Write as _;
        let mut encoded = String::new();
        for byte in Sha256::digest(secret.as_bytes()) {
            let _ = write!(encoded, "{byte:02x}");
        }
        encoded
    };
    assert_eq!(
        audits[0].message_sha256.as_deref(),
        Some(expected_hash.as_str())
    );
    assert_eq!(audits[1].action, "restart");
    let reads = sink.reads.lock().unwrap();
    assert_eq!(reads.len(), 3);
    let intent = ControlAudit::from_host_read(&reads[0])?.unwrap();
    assert_eq!(intent.receipt, "uncertain");
    assert!(intent.invalidates_reuse());
    assert!(reads.iter().all(|read| read.occurrence == 0));
    let serialized = serde_json::to_string(&*reads).unwrap();
    assert!(!serialized.contains(secret));
    let events = serde_json::to_string(&*sink.events.lock().unwrap()).unwrap();
    assert!(!events.contains(secret));
    let command = ControlCommand::SteerAgent {
        id: "agent-1".into(),
        generation: 1,
        message: secret.into(),
    };
    assert!(!format!("{command:?}").contains(secret));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn uncertain_steer_timeout_is_not_resent() -> Result<(), String> {
    let (attempts_tx, mut attempts_rx) = watch::channel(0);
    let backend = Arc::new(SteerBackend::new(attempts_tx, true));
    let scheduler = Arc::new(Scheduler::new(backend.clone(), Limits::default(), None)?);
    let task_scheduler = scheduler.clone();
    let task =
        tokio::spawn(async move { task_scheduler.start_agent(AgentSpec::new("initial")).await });
    wait_for_attempt(&mut attempts_rx, 1).await;

    let first = scheduler.steer_agent("agent-1", 1, "first".into()).await?;
    assert_eq!(first.receipt, SteerReceipt::Uncertain);
    assert_eq!(first.status.state, "uncertain");
    assert!(!first.status.can_steer);
    let second = scheduler.steer_agent("agent-1", 1, "second".into()).await?;
    assert_eq!(second.receipt, SteerReceipt::Rejected);
    assert_eq!(backend.requests.lock().unwrap().len(), 1);
    let audits = scheduler.control_audits()?;
    assert_eq!(audits[0].receipt, "uncertain");
    assert!(audits[0].invalidates_reuse());
    assert_eq!(audits[1].receipt, "rejected");
    assert!(!audits[1].invalidates_reuse());

    scheduler.stop_agent_generation("agent-1", 1).await?;
    let _ = task.await.unwrap()?;
    Ok(())
}

#[tokio::test]
async fn default_backend_reports_steer_unsupported() -> Result<(), String> {
    let backend = Arc::new(FakeBackend::new(vec![FakePlan {
        delay: Duration::from_secs(30),
        events: vec![],
        outcome: AgentOutcome::Stopped,
    }]));
    let scheduler = Arc::new(Scheduler::new(backend.clone(), Limits::default(), None)?);
    let task_scheduler = scheduler.clone();
    let task =
        tokio::spawn(async move { task_scheduler.start_agent(AgentSpec::new("wait")).await });
    tokio::time::timeout(Duration::from_secs(2), async {
        while backend.active() == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    let outcome = scheduler.steer_agent("agent-1", 1, "focus".into()).await?;
    assert_eq!(outcome.receipt, SteerReceipt::Unsupported);
    assert!(!outcome.status.can_steer);
    assert!(
        outcome
            .status
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("support"))
    );
    scheduler.stop_agent_generation("agent-1", 1).await?;
    let _ = task.await.unwrap()?;
    Ok(())
}

#[test]
fn control_audit_invalidates_corrected_agent_and_descendants_on_resume() {
    let previous = AgentSpec::new("previous");
    let corrected = AgentSpec::new("corrected");
    let descendant = AgentSpec::new("descendant");
    let completed = |text: &str| AgentOutcome::Completed {
        text: text.into(),
        value: None,
        worktree: None,
    };
    let mut entries = vec![
        wf_store::JournalEntry::AgentStarted {
            seq: 1,
            agent_id: "agent-1".into(),
            key: agent_key(&previous, 0),
            sandbox: previous.sandbox,
            isolated: false,
            phase: None,
        },
        wf_store::JournalEntry::AgentFinished {
            seq: 2,
            agent_id: "agent-1".into(),
            outcome: completed("first"),
            tokens: 0,
            usage: None,
        },
        wf_store::JournalEntry::AgentStarted {
            seq: 3,
            agent_id: "agent-2".into(),
            key: agent_key(&corrected, 0),
            sandbox: corrected.sandbox,
            isolated: false,
            phase: None,
        },
        wf_store::JournalEntry::AgentStarted {
            seq: 4,
            agent_id: "agent-3".into(),
            key: agent_key(&descendant, 0),
            sandbox: descendant.sandbox,
            isolated: false,
            phase: None,
        },
    ];
    let audit = ControlAudit {
        agent_id: "agent-2".into(),
        generation: 1,
        action: "steer".into(),
        message_sha256: Some("a".repeat(64)),
        receipt: "accepted".into(),
    };
    entries.push(wf_store::JournalEntry::HostRead {
        seq: 5,
        read: audit.to_host_read().unwrap(),
    });
    entries.push(wf_store::JournalEntry::AgentFinished {
        seq: 6,
        agent_id: "agent-2".into(),
        outcome: completed("second"),
        tokens: 0,
        usage: None,
    });
    entries.push(wf_store::JournalEntry::AgentFinished {
        seq: 7,
        agent_id: "agent-3".into(),
        outcome: completed("third"),
        tokens: 0,
        usage: None,
    });
    let mut policy = ReusePolicy::from_journal(&entries).unwrap();
    assert!(matches!(
        policy.decide(&agent_key(&previous, 0), &previous),
        ReuseDecision::Reuse(_)
    ));
    assert_eq!(
        policy.decide(&agent_key(&corrected, 0), &corrected),
        ReuseDecision::Run
    );
    assert_eq!(
        policy.decide(&agent_key(&descendant, 0), &descendant),
        ReuseDecision::Run
    );

    let mut harmless = entries.clone();
    if let wf_store::JournalEntry::HostRead { seq, read } = &mut harmless[4] {
        *read = ControlAudit {
            receipt: "rejected".into(),
            ..audit
        }
        .to_host_read()
        .unwrap();
        *seq = 5;
    }
    let mut policy = ReusePolicy::from_journal(&harmless).unwrap();
    assert!(matches!(
        policy.decide(&agent_key(&corrected, 0), &corrected),
        ReuseDecision::Reuse(_)
    ));
}

#[derive(Default)]
struct CountingBackend(AtomicUsize);

impl AgentBackend for CountingBackend {
    fn run(
        &self,
        _spec: AgentSpec,
        _events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
    ) -> BackendFuture<'_, AgentOutcome> {
        Box::pin(async move {
            self.0.fetch_add(1, Ordering::SeqCst);
            cancel.cancelled().await;
            AgentOutcome::Stopped
        })
    }
}

struct SiblingBackend {
    attempts: watch::Sender<usize>,
    ids: Mutex<std::collections::BTreeMap<String, String>>,
    released: AtomicUsize,
    release_fast: tokio::sync::Notify,
}

impl AgentBackend for SiblingBackend {
    fn supports_steer(&self) -> bool {
        true
    }

    fn run(
        &self,
        _spec: AgentSpec,
        _events: mpsc::Sender<AgentEvent>,
        _cancel: CancellationToken,
    ) -> BackendFuture<'_, AgentOutcome> {
        Box::pin(async { AgentOutcome::Stopped })
    }

    fn run_controlled(
        &self,
        spec: AgentSpec,
        _events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
        _steering: mpsc::Receiver<SteerRequest>,
    ) -> BackendFuture<'_, AgentOutcome> {
        Box::pin(async move {
            let count = (*self.attempts.borrow()).saturating_add(1);
            self.attempts.send_replace(count);
            if let Some(id) = spec.agent_id {
                self.ids.lock().unwrap().insert(spec.prompt.clone(), id);
            }
            if spec.prompt == "slow" {
                cancel.cancelled().await;
                tokio::time::sleep(Duration::from_millis(20)).await;
                self.released.fetch_add(1, Ordering::SeqCst);
                AgentOutcome::Stopped
            } else {
                self.release_fast.notified().await;
                AgentOutcome::Completed {
                    text: "fast".into(),
                    value: None,
                    worktree: None,
                }
            }
        })
    }
}

#[tokio::test]
async fn stopping_one_agent_waits_release_without_cancelling_siblings() -> Result<(), String> {
    let (attempts_tx, mut attempts_rx) = watch::channel(0);
    let backend = Arc::new(SiblingBackend {
        attempts: attempts_tx,
        ids: Mutex::new(std::collections::BTreeMap::new()),
        released: AtomicUsize::new(0),
        release_fast: tokio::sync::Notify::new(),
    });
    let scheduler = Arc::new(Scheduler::new(backend.clone(), Limits::default(), None)?);
    let script = crate::parse_script(
        "export const meta={name:'siblings',description:'control'};
         return await parallel([()=>agent('slow'),()=>agent('fast')]);",
    )
    .unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            let run_scheduler = scheduler.clone();
            let task = tokio::task::spawn_local(async move {
                crate::run_workflow(
                    crate::RunInput {
                        root_identity: None,
                        script,
                        args: serde_json::Value::Null,
                        budget_total: None,
                        limits: Limits::default(),
                    },
                    run_scheduler,
                )
                .await
            });
            wait_for_attempt(&mut attempts_rx, 2).await;
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    if backend.ids.lock().unwrap().len() >= 2 {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            })
            .await
            .unwrap();
            let (slow, fast) = {
                let ids = backend.ids.lock().unwrap();
                let slow = ids.get("slow").cloned().unwrap();
                let fast = ids.get("fast").cloned().unwrap();
                (slow, fast)
            };
            scheduler.stop_agent_generation(&slow, 1).await?;
            assert_eq!(backend.released.load(Ordering::SeqCst), 1);
            let fast_status = scheduler.inspect_agent(&fast, 1)?;
            assert_eq!(fast_status.state, "running");
            backend.release_fast.notify_one();
            let output = tokio::time::timeout(Duration::from_secs(2), task)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(output.status, crate::RunStatus::Completed);
            assert!(output.result.to_string().contains("fast"));
            assert_eq!(*backend.attempts.borrow(), 2);
            Ok(())
        })
        .await
}

#[derive(Default)]
struct PlainRunBackend {
    runs: AtomicUsize,
    controlled_calls: AtomicUsize,
}

impl AgentBackend for PlainRunBackend {
    fn run(
        &self,
        _spec: AgentSpec,
        _events: mpsc::Sender<AgentEvent>,
        _cancel: CancellationToken,
    ) -> BackendFuture<'_, AgentOutcome> {
        Box::pin(async move {
            self.runs.fetch_add(1, Ordering::SeqCst);
            AgentOutcome::Completed {
                text: "plain".into(),
                value: None,
                worktree: None,
            }
        })
    }

    fn run_controlled(
        &self,
        _spec: AgentSpec,
        _events: mpsc::Sender<AgentEvent>,
        _cancel: CancellationToken,
        _steering: mpsc::Receiver<SteerRequest>,
    ) -> BackendFuture<'_, AgentOutcome> {
        Box::pin(async move {
            self.controlled_calls.fetch_add(1, Ordering::SeqCst);
            AgentOutcome::Failed {
                reason: "run_controlled called for plain backend".into(),
                kind: FailureKind::Generic,
                retryable: false,
            }
        })
    }
}

#[tokio::test]
async fn plain_backend_without_steer_calls_run_directly() -> Result<(), String> {
    let backend = Arc::new(PlainRunBackend::default());
    let scheduler = Scheduler::new(backend.clone(), Limits::default(), None)?;
    scheduler
        .start_agent(AgentSpec::new("plain fixture"))
        .await?;
    assert_eq!(backend.runs.load(Ordering::SeqCst), 1);
    assert_eq!(backend.controlled_calls.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn steering_preserves_capability_gating_for_plain_backends() -> Result<(), String> {
    let backend = Arc::new(CountingBackend::default());
    let scheduler = Scheduler::new(backend, Limits::default(), None)?;
    let task_scheduler = Arc::new(scheduler);
    let task = tokio::spawn({
        let scheduler = task_scheduler.clone();
        async move { scheduler.start_agent(AgentSpec::new("fixture")).await }
    });
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if task_scheduler.inspect_agent("agent-1", 1).is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    let outcome = task_scheduler
        .steer_agent("agent-1", 1, "fixture instruction".into())
        .await?;
    assert_eq!(outcome.receipt, SteerReceipt::Unsupported);
    assert!(!outcome.status.can_steer);
    task_scheduler.stop_agent_generation("agent-1", 1).await?;
    let _ = task.await.unwrap()?;
    Ok(())
}
