//! Host-provided quota wake scheduling for opted-in usage-limit recovery.

/// Durable, nonblocking wake interface implemented by the host watcher.
pub trait QuotaWake: Send + Sync {
    /// Arms a durable wake for an absolute UTC reset.
    ///
    /// # Errors
    /// Reports a host persistence failure while arming the alarm.
    fn arm(&self, reset_utc_ms: u64, agent_id: &str) -> Result<bool, String>;
    /// Cancels any armed wake because manual control or stop took over.
    fn cancel(&self);
    /// Signals that observed work made progress after a quota reset.
    fn progress(&self);
    /// Reports whether the armed wake is due, without blocking.
    fn due(&self) -> bool;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PauseReason {
    #[default]
    Running,
    Manual,
    Quota,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ArmedQuota {
    pub(crate) agent_id: String,
    pub(crate) generation: u32,
    pub(crate) reset_utc_ms: u64,
}

#[derive(Debug, Default)]
pub(crate) struct PauseState {
    pub(crate) reason: PauseReason,
    pub(crate) resets_without_progress: u8,
    pub(crate) armed: Option<ArmedQuota>,
}

#[cfg(test)]
mod tests {
    use super::QuotaWake;
    use crate::Scheduler;
    use std::{
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, SystemTime, UNIX_EPOCH},
    };
    use wf_core::{
        AgentOutcome, AgentSpec, FailureKind, Limits, RunEvent, SandboxMode,
        fake::{FakeBackend, FakePlan},
    };

    #[derive(Default)]
    struct WakeState {
        armed: Vec<(u64, String)>,
        cancels: usize,
        progresses: usize,
        arm_ok: bool,
        arm_error: Option<String>,
    }

    #[derive(Default)]
    struct FakeWake {
        state: Mutex<WakeState>,
        due: AtomicBool,
    }

    impl QuotaWake for FakeWake {
        fn arm(&self, reset_utc_ms: u64, agent_id: &str) -> Result<bool, String> {
            let mut state = self
                .state
                .lock()
                .map_err(|_| "fake wake lock poisoned".to_string())?;
            if let Some(error) = state.arm_error.clone() {
                return Err(error);
            }
            state.armed.push((reset_utc_ms, agent_id.into()));
            Ok(state.arm_ok)
        }

        fn cancel(&self) {
            if let Ok(mut state) = self.state.lock() {
                state.cancels += 1;
                state.armed.clear();
            }
        }

        fn progress(&self) {
            if let Ok(mut state) = self.state.lock() {
                state.progresses += 1;
            }
        }

        fn due(&self) -> bool {
            self.due.load(Ordering::SeqCst)
        }
    }

    impl FakeWake {
        fn new(arm_ok: bool) -> Arc<Self> {
            Arc::new(Self {
                state: Mutex::new(WakeState {
                    arm_ok,
                    ..WakeState::default()
                }),
                due: AtomicBool::new(false),
            })
        }

        fn armed(&self) -> Vec<(u64, String)> {
            self.state
                .lock()
                .map(|state| state.armed.clone())
                .unwrap_or_default()
        }

        fn cancels(&self) -> usize {
            self.state.lock().map_or(0, |state| state.cancels)
        }

        fn progresses(&self) -> usize {
            self.state.lock().map_or(0, |state| state.progresses)
        }
    }

    fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| {
                u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
            })
    }

    fn future_reset() -> u64 {
        now_ms().saturating_add(60_000)
    }

    fn usage_limit(reset_utc_ms: u64) -> FakePlan {
        FakePlan {
            delay: Duration::ZERO,
            events: vec![],
            outcome: AgentOutcome::Failed {
                reason: "usage limit reached".into(),
                retryable: false,
                kind: FailureKind::UsageLimit { reset_utc_ms },
            },
        }
    }

    fn quota_exhausted() -> FakePlan {
        FakePlan {
            delay: Duration::ZERO,
            events: vec![],
            outcome: AgentOutcome::Failed {
                reason: "quota exhausted".into(),
                retryable: false,
                kind: FailureKind::QuotaExhausted,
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

    fn scheduler(
        plans: Vec<FakePlan>,
        wake: Option<Arc<dyn QuotaWake>>,
    ) -> (Arc<Scheduler>, Arc<FakeBackend>) {
        let backend = Arc::new(FakeBackend::new(plans));
        let limits = Limits {
            max_concurrent: 2,
            ..Limits::default()
        };
        let mut scheduler = Scheduler::new(backend.clone(), limits, None).unwrap();
        if let Some(wake) = wake {
            scheduler = scheduler.with_quota_wake(wake);
        }
        (Arc::new(scheduler), backend)
    }

    fn limit_messages(scheduler: &Scheduler) -> Vec<String> {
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

    fn finishes(scheduler: &Scheduler) -> Vec<AgentOutcome> {
        scheduler
            .events()
            .unwrap()
            .into_iter()
            .filter_map(|event| match event {
                RunEvent::AgentFinished { outcome, .. } => Some(outcome),
                _ => None,
            })
            .collect()
    }

    async fn wait_for_armed(wake: &FakeWake) {
        for _ in 0..100 {
            if !wake.armed().is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn auto_resume_waits_for_due_without_holding_backend_and_retries_same_id() {
        let wake = FakeWake::new(true);
        let (scheduler, backend) = scheduler(
            vec![usage_limit(future_reset()), completed()],
            Some(wake.clone()),
        );
        let task_scheduler = scheduler.clone();
        let mut task =
            tokio::spawn(async move { task_scheduler.start_agent(AgentSpec::new("quota")).await });
        wait_for_armed(&wake).await;
        assert!(scheduler.is_paused());
        assert_eq!(backend.active(), 0);
        assert_eq!(backend.requests().unwrap().len(), 1);
        assert_eq!(wake.armed().len(), 1);
        wake.due.store(true, Ordering::SeqCst);
        let result = tokio::time::timeout(Duration::from_secs(5), &mut task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(result, "ok");
        let requests = backend.requests().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].agent_id, requests[1].agent_id);
        assert!(!scheduler.is_paused());
        assert_eq!(wake.progresses(), 1);
        let messages = limit_messages(&scheduler);
        assert!(
            messages
                .iter()
                .any(|message| message.contains("quota reset reached")),
            "{messages:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn without_wake_preserves_v2_quota_pause() {
        let (scheduler, backend) = scheduler(vec![quota_exhausted(), completed()], None);
        let first = scheduler
            .start_agent(AgentSpec::new("quota"))
            .await
            .unwrap();
        assert_eq!(first, serde_json::Value::Null);
        assert!(scheduler.is_paused());
        assert!(
            limit_messages(&scheduler)
                .iter()
                .any(|message| message == "API quota exhausted; run paused automatically")
        );
        let second_scheduler = scheduler.clone();
        let mut second =
            tokio::spawn(
                async move { second_scheduler.start_agent(AgentSpec::new("queued")).await },
            );
        assert!(
            tokio::time::timeout(Duration::from_millis(1), &mut second)
                .await
                .is_err()
        );
        assert_eq!(backend.requests().unwrap().len(), 1);
        scheduler.continue_run();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), second)
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
            "ok"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn workspace_write_usage_limit_never_arms_or_retries() {
        let wake = FakeWake::new(true);
        let (scheduler, backend) = scheduler(
            vec![usage_limit(future_reset()), completed()],
            Some(wake.clone()),
        );
        let mut spec = AgentSpec::new("writing");
        spec.sandbox = SandboxMode::WorkspaceWrite;
        assert_eq!(
            scheduler.start_agent(spec).await.unwrap(),
            serde_json::Value::Null
        );
        assert!(scheduler.is_paused());
        assert_eq!(wake.armed(), [] as [(u64, std::string::String); 0]);
        assert_eq!(backend.requests().unwrap().len(), 1);
        assert!(
            limit_messages(&scheduler)
                .iter()
                .any(|message| message.contains("not read-only without a session"))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn past_or_too_distant_reset_never_arms() {
        for reset in [
            now_ms().saturating_sub(1_000),
            now_ms() + 25 * 60 * 60 * 1000,
        ] {
            let wake = FakeWake::new(true);
            let (scheduler, backend) =
                scheduler(vec![usage_limit(reset), completed()], Some(wake.clone()));
            assert_eq!(
                scheduler
                    .start_agent(AgentSpec::new("range"))
                    .await
                    .unwrap(),
                serde_json::Value::Null
            );
            assert!(scheduler.is_paused());
            assert_eq!(wake.armed(), [] as [(u64, std::string::String); 0]);
            assert_eq!(backend.requests().unwrap().len(), 1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn manual_pause_invalidates_armed_wake_and_preserves_manual_control() {
        let wake = FakeWake::new(true);
        let (scheduler, backend) = scheduler(
            vec![usage_limit(future_reset()), completed()],
            Some(wake.clone()),
        );
        let task_scheduler = scheduler.clone();
        let task =
            tokio::spawn(async move { task_scheduler.start_agent(AgentSpec::new("pause")).await });
        wait_for_armed(&wake).await;
        scheduler.pause();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), task)
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
            serde_json::Value::Null
        );
        assert_eq!(wake.cancels(), 1);
        assert_eq!(backend.requests().unwrap().len(), 1);
        assert!(scheduler.is_paused());
    }

    #[tokio::test(start_paused = true)]
    async fn stop_invalidates_armed_wake_without_retry() {
        let wake = FakeWake::new(true);
        let (scheduler, backend) = scheduler(
            vec![usage_limit(future_reset()), completed()],
            Some(wake.clone()),
        );
        let task_scheduler = scheduler.clone();
        let task =
            tokio::spawn(async move { task_scheduler.start_agent(AgentSpec::new("stop")).await });
        wait_for_armed(&wake).await;
        scheduler.stop();
        let _ = tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(wake.cancels(), 1);
        assert_eq!(backend.requests().unwrap().len(), 1);
        assert!(
            finishes(&scheduler)
                .iter()
                .any(|outcome| matches!(outcome, AgentOutcome::Stopped))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn two_consecutive_resets_without_progress_return_to_manual() {
        let wake = FakeWake::new(true);
        let (scheduler, backend) = scheduler(
            vec![
                usage_limit(future_reset()),
                usage_limit(future_reset()),
                completed(),
            ],
            Some(wake.clone()),
        );
        let task_scheduler = scheduler.clone();
        let mut task =
            tokio::spawn(async move { task_scheduler.start_agent(AgentSpec::new("twice")).await });
        wait_for_armed(&wake).await;
        assert_eq!(wake.armed().len(), 1);
        wake.due.store(true, Ordering::SeqCst);
        let result = tokio::time::timeout(Duration::from_secs(5), &mut task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(result, serde_json::Value::Null);
        assert_eq!(backend.requests().unwrap().len(), 2);
        assert!(scheduler.is_paused());
        assert!(
            limit_messages(&scheduler)
                .iter()
                .any(|message| message.contains("two consecutive resets without progress"))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn unreliable_arm_falls_back_to_quota_pause() {
        let wake = FakeWake::new(false);
        let (scheduler, backend) = scheduler(
            vec![usage_limit(future_reset()), completed()],
            Some(wake.clone()),
        );
        assert_eq!(
            scheduler
                .start_agent(AgentSpec::new("unarmed"))
                .await
                .unwrap(),
            serde_json::Value::Null
        );
        assert!(scheduler.is_paused());
        assert_eq!(backend.requests().unwrap().len(), 1);
        assert!(
            limit_messages(&scheduler)
                .iter()
                .any(|message| message.contains("was not armed"))
        );
    }
}
