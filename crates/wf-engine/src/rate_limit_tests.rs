use crate::Scheduler;
use std::{sync::Arc, time::Duration};
use wf_core::{
    AgentOutcome, AgentSpec, FailureKind, Limits, RunEvent,
    fake::{FakeBackend, FakePlan},
};

fn failed(reason: &str, retryable: bool) -> FakePlan {
    FakePlan {
        delay: Duration::ZERO,
        events: vec![],
        outcome: AgentOutcome::Failed {
            reason: reason.into(),
            retryable,
            kind: if retryable {
                FailureKind::RateLimit {
                    retry_after_ms: None,
                }
            } else {
                FailureKind::QuotaExhausted
            },
        },
    }
}

fn completed() -> FakePlan {
    FakePlan {
        delay: Duration::ZERO,
        events: vec![],
        outcome: AgentOutcome::Completed {
            text: "ok".into(),
            value: None,
            worktree: None,
        },
    }
}

fn scheduler(plans: Vec<FakePlan>) -> (Scheduler, Arc<FakeBackend>) {
    let backend = Arc::new(FakeBackend::new(plans));
    let limits = Limits {
        max_concurrent: 4,
        ..Limits::default()
    };
    (
        Scheduler::new(backend.clone(), limits, None).unwrap(),
        backend,
    )
}

fn limits(scheduler: &Scheduler) -> Vec<String> {
    scheduler
        .events()
        .unwrap()
        .into_iter()
        .filter_map(|event| match event {
            RunEvent::Limit { message } => Some(message),
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn simultaneous_rate_limits_reduce_concurrency_only_once() {
    let mut plans = vec![failed("HTTP 429", true); 4];
    plans.extend([completed(), completed(), completed(), completed()]);
    let (scheduler, _) = scheduler(plans);
    let scheduler = Arc::new(scheduler);
    let mut tasks = tokio::task::JoinSet::new();
    for index in 0..4 {
        let scheduler = scheduler.clone();
        tasks.spawn(async move {
            scheduler
                .start_agent(AgentSpec::new(format!("wave {index}")))
                .await
        });
    }
    while let Some(result) = tasks.join_next().await {
        assert_eq!(result.unwrap().unwrap(), "ok");
    }
    let messages = limits(&scheduler);
    assert_eq!(
        messages
            .iter()
            .filter(|message| message.contains(" reduced "))
            .count(),
        1,
        "{messages:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn rate_limit_triggers_exponential_backoff_and_reduces_concurrency() {
    let mut plans = vec![failed("HTTP 429: rate limit exceeded", true); 3];
    plans.push(completed());
    let (scheduler, backend) = scheduler(plans);
    let start = tokio::time::Instant::now();
    assert_eq!(
        scheduler
            .start_agent(AgentSpec::new("retry"))
            .await
            .unwrap(),
        "ok"
    );
    assert_eq!(backend.requests().unwrap().len(), 4);
    assert!(
        (Duration::from_secs(11)..=Duration::from_secs(17)).contains(&start.elapsed()),
        "{:?}",
        start.elapsed()
    );
    let messages = limits(&scheduler);
    assert!(
        messages
            .iter()
            .any(|message| message.contains("AIMD concurrency reduced from 4 to 2")),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|message| message.contains("AIMD concurrency reduced from 2 to 1")),
        "{messages:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn sustained_success_recovers_aimd_concurrency_up_to_limit() {
    let mut plans = vec![failed("HTTP 429: rate limit exceeded", true)];
    plans.extend([
        completed(),
        completed(),
        completed(),
        completed(),
        completed(),
        completed(),
    ]);
    let (scheduler, _) = scheduler(plans);
    for _ in 0..6 {
        assert_eq!(
            scheduler
                .start_agent(AgentSpec::new("recover"))
                .await
                .unwrap(),
            "ok"
        );
    }
    let messages = limits(&scheduler);
    assert!(
        messages
            .iter()
            .any(|message| message.contains("AIMD concurrency increased from 2 to 3")),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|message| message.contains("AIMD concurrency increased from 3 to 4")),
        "{messages:?}"
    );
    assert!(
        !messages
            .iter()
            .any(|message| message.contains("increased from 4")),
        "{messages:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn quota_exhausted_auto_pauses_scheduler_and_emits_limit() {
    let (scheduler, backend) = scheduler(vec![failed("insufficient_quota", false), completed()]);
    assert_eq!(
        scheduler
            .start_agent(AgentSpec::new("quota"))
            .await
            .unwrap(),
        serde_json::Value::Null
    );
    assert!(scheduler.is_paused());
    let mut second = scheduler.start_agent(AgentSpec::new("queued"));
    assert!(
        tokio::time::timeout(Duration::from_millis(1), second.as_mut())
            .await
            .is_err()
    );
    assert_eq!(backend.requests().unwrap().len(), 1);
    assert!(
        limits(&scheduler)
            .iter()
            .any(|message| message == "API quota exhausted; run paused automatically")
    );
    scheduler.continue_run();
    assert_eq!(second.await.unwrap(), "ok");
}

#[tokio::test(start_paused = true)]
async fn limiter_releases_old_slots_and_enforces_the_reduced_limit() {
    let limiter = crate::adaptive::AdaptiveLimiter::new(4);
    let mut holding = vec![
        limiter.acquire().await.unwrap(),
        limiter.acquire().await.unwrap(),
        limiter.acquire().await.unwrap(),
        limiter.acquire().await.unwrap(),
    ];
    assert_eq!(limiter.reduce().unwrap(), Some((4, 2)));
    holding.truncate(2);
    let mut next = std::pin::pin!(limiter.acquire());
    assert!(
        tokio::time::timeout(Duration::from_millis(1), next.as_mut())
            .await
            .is_err()
    );
    holding.truncate(1);
    holding.push(next.await.unwrap());
    assert_eq!(limiter.complete().unwrap(), None);
    assert_eq!(limiter.complete().unwrap(), Some((2, 3)));
    holding.push(limiter.acquire().await.unwrap());
    assert_eq!(holding.len(), 3);
}

#[tokio::test(start_paused = true)]
async fn provider_retry_after_replaces_the_default_backoff() {
    let mut plan = failed("busy", true);
    let AgentOutcome::Failed { kind, .. } = &mut plan.outcome else {
        panic!("expected failure")
    };
    *kind = FailureKind::RateLimit {
        retry_after_ms: Some(333),
    };
    let (scheduler, _) = scheduler(vec![plan, completed()]);
    let now = tokio::time::Instant::now();
    assert_eq!(
        scheduler
            .start_agent(AgentSpec::new("retry after"))
            .await
            .unwrap(),
        "ok"
    );
    assert!(
        (Duration::from_millis(333)..Duration::from_millis(350)).contains(&now.elapsed()),
        "{:?}",
        now.elapsed()
    );
}
