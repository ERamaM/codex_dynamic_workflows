//! Experimental per-scheduler compatibility grouping for prompt-cache warmup.
//!
//! The first compatible invocation is admitted alone. Its siblings wait without
//! holding a concurrency permit until the leader receives its first response
//! event, fails/stops/is dropped, or the five-second warmup cap expires.

use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use wf_core::{AgentEvent, AgentSpec};

const WARMUP_CAP: Duration = Duration::from_secs(5);

pub(super) struct WarmupGroups {
    groups: Mutex<BTreeMap<String, Arc<Group>>>,
    cap: Duration,
}

struct Group {
    released: watch::Sender<bool>,
    deadline: tokio::time::Instant,
}

pub(super) struct WarmupGuard {
    groups: Arc<WarmupGroups>,
    key: String,
    group: Arc<Group>,
}

pub(super) enum Admission {
    Guard(WarmupGuard),
    Proceed,
    Stopped,
}

impl Default for WarmupGroups {
    fn default() -> Self {
        Self::new()
    }
}

impl WarmupGroups {
    pub(super) fn new() -> Self {
        Self {
            groups: Mutex::new(BTreeMap::new()),
            cap: WARMUP_CAP,
        }
    }

    pub(super) async fn acquire(
        self: &Arc<Self>,
        key: String,
        cancel: &CancellationToken,
        scope: &CancellationToken,
    ) -> Result<Admission, String> {
        let group = {
            let mut groups = self
                .groups
                .lock()
                .map_err(|_| "warmup lock poisoned".to_string())?;
            if let Some(group) = groups.get(&key) {
                Arc::clone(group)
            } else {
                let group = Arc::new(Group {
                    released: watch::channel(false).0,
                    deadline: tokio::time::Instant::now() + self.cap,
                });
                groups.insert(key.clone(), Arc::clone(&group));
                return Ok(Admission::Guard(WarmupGuard {
                    groups: Arc::clone(self),
                    key,
                    group,
                }));
            }
        };
        let receiver = group.released.subscribe();
        let deadline = group.deadline;
        self.wait_for_release(key, group, receiver, deadline, cancel, scope)
            .await
    }

    async fn wait_for_release(
        &self,
        key: String,
        group: Arc<Group>,
        mut receiver: watch::Receiver<bool>,
        deadline: tokio::time::Instant,
        cancel: &CancellationToken,
        scope: &CancellationToken,
    ) -> Result<Admission, String> {
        let released = *receiver.borrow_and_update();
        if released {
            return Ok(Admission::Proceed);
        }
        tokio::select! {
            biased;
            () = cancel.cancelled() => return Ok(Admission::Stopped),
            () = scope.cancelled() => return Ok(Admission::Stopped),
            _ = receiver.changed() => {}
            () = tokio::time::sleep_until(deadline) => {
                self.release(&key, &group);
            }
        }
        Ok(Admission::Proceed)
    }

    fn release(&self, key: &str, group: &Arc<Group>) {
        if let Ok(mut groups) = self.groups.lock()
            && groups
                .get(key)
                .is_some_and(|current| Arc::ptr_eq(current, group))
        {
            groups.remove(key);
        }
        group.released.send_replace(true);
    }
}

impl Drop for WarmupGuard {
    fn drop(&mut self) {
        self.groups.release(&self.key, &self.group);
    }
}

/// Whether an event proves the provider has started answering the leader.
pub(super) fn is_response_event(event: &AgentEvent) -> bool {
    !matches!(event, AgentEvent::Heartbeat)
}

/// Builds an isolated compatibility key from the fields capable of sharing a
/// provider prompt cache. Presentation and timeout fields are intentionally
/// excluded; project, session and exact prompt identity are included.
pub(super) fn compatibility_key(
    spec: &AgentSpec,
    repository_state: Option<&str>,
    session: Option<&str>,
) -> Result<String, String> {
    let resolved_type = spec.resolved_type.as_ref().map(|kind| {
        serde_json::json!({
            "name": kind.name,
            "digest": kind.digest,
            "source": kind.source,
        })
    });
    let value = serde_json::json!({
        "identity": "scheduler",
        "model": spec.model,
        "effort": spec.effort,
        "agent_type": spec.agent_type,
        "resolved_type": resolved_type,
        "tools": serde_json::Value::Null,
        "schema": spec.schema,
        "sandbox": spec.sandbox,
        "isolation": spec.isolation,
        "cwd": repository_state,
        "session": session,
        "workflow_child": spec.workflow_child,
        "prefix": spec.prompt,
    });
    let bytes = serde_json::to_vec(&value).map_err(|error| error.to_string())?;
    let mut key = String::with_capacity(64);
    for byte in Sha256::digest(&bytes) {
        let _ = write!(key, "{byte:02x}");
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::{Admission, WarmupGroups, compatibility_key, is_response_event};
    use crate::Scheduler;
    use serde_json::{Value, json};
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };
    use tokio::sync::{Notify, mpsc};
    use tokio_util::sync::CancellationToken;
    use wf_core::{
        AgentBackend, AgentEvent, AgentOutcome, AgentSpec, BackendFuture, FailureKind, Limits,
    };

    const TIMEOUT: Duration = Duration::from_secs(1);

    fn completed(text: &str) -> AgentOutcome {
        AgentOutcome::Completed {
            text: text.into(),
            value: None,
            worktree: None,
        }
    }

    #[test]
    fn compatibility_key_separates_identity_fields() {
        let base = AgentSpec::new("same prefix");
        let key = compatibility_key(&base, Some("repo-a"), Some("session-a")).unwrap();
        assert_eq!(
            key,
            compatibility_key(&base, Some("repo-a"), Some("session-a")).unwrap()
        );
        let variants = [
            AgentSpec {
                model: Some("other".into()),
                ..base.clone()
            },
            AgentSpec {
                effort: Some("high".into()),
                ..base.clone()
            },
            AgentSpec {
                agent_type: Some("reviewer".into()),
                ..base.clone()
            },
            AgentSpec {
                schema: Some(json!({"type": "object"})),
                ..base.clone()
            },
            AgentSpec {
                sandbox: wf_core::SandboxMode::WorkspaceWrite,
                ..base.clone()
            },
            AgentSpec {
                prompt: "different prefix".into(),
                ..base.clone()
            },
            AgentSpec {
                workflow_child: Some("child-1".into()),
                ..base.clone()
            },
        ];
        for variant in variants {
            assert_ne!(
                key,
                compatibility_key(&variant, Some("repo-a"), Some("session-a")).unwrap()
            );
        }
        assert_ne!(
            key,
            compatibility_key(&base, Some("repo-b"), Some("session-a")).unwrap()
        );
        assert_ne!(
            key,
            compatibility_key(&base, Some("repo-a"), Some("session-b")).unwrap()
        );
    }

    #[test]
    fn heartbeat_is_not_a_response_event() {
        assert!(!is_response_event(&AgentEvent::Heartbeat));
        assert!(is_response_event(&AgentEvent::Activity {
            kind: wf_core::ActivityKind::Message,
            text: "hello".into(),
            truncated: false,
        }));
    }

    #[tokio::test]
    async fn disabled_warmup_allows_compatible_agents_concurrently() {
        struct Overlap(AtomicUsize, AtomicUsize);
        impl AgentBackend for Overlap {
            fn run(
                &self,
                _spec: AgentSpec,
                _events: mpsc::Sender<AgentEvent>,
                _cancel: CancellationToken,
            ) -> BackendFuture<'_, AgentOutcome> {
                Box::pin(async move {
                    let active = self.0.fetch_add(1, Ordering::SeqCst) + 1;
                    self.1.fetch_max(active, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    self.0.fetch_sub(1, Ordering::SeqCst);
                    completed("ok")
                })
            }
        }
        let backend = Arc::new(Overlap(AtomicUsize::new(0), AtomicUsize::new(0)));
        let scheduler = Arc::new(
            Scheduler::new(backend.clone(), Limits::default(), None)
                .unwrap()
                .with_cache_warmup(false),
        );
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..2 {
            let scheduler = Arc::clone(&scheduler);
            tasks.spawn(async move { scheduler.start_agent(AgentSpec::new("same")).await });
        }
        while let Some(result) = tasks.join_next().await {
            assert_eq!(result.unwrap().unwrap(), json!("ok"));
        }
        assert_eq!(backend.1.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn sibling_waits_for_first_response_then_runs() {
        #[derive(Default)]
        struct Gated {
            calls: AtomicUsize,
            leader_started: Notify,
            allow_response: Notify,
            allow_finish: Notify,
            sibling_started: Notify,
        }
        impl AgentBackend for Gated {
            fn run(
                &self,
                _spec: AgentSpec,
                events: mpsc::Sender<AgentEvent>,
                _cancel: CancellationToken,
            ) -> BackendFuture<'_, AgentOutcome> {
                Box::pin(async move {
                    if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                        self.leader_started.notify_one();
                        self.allow_response.notified().await;
                        let _ = events
                            .send(AgentEvent::Activity {
                                kind: wf_core::ActivityKind::Message,
                                text: "first".into(),
                                truncated: false,
                            })
                            .await;
                        self.allow_finish.notified().await;
                        completed("leader")
                    } else {
                        self.sibling_started.notify_one();
                        completed("sibling")
                    }
                })
            }
        }
        let backend = Arc::new(Gated::default());
        let scheduler = Arc::new(
            Scheduler::new(backend.clone(), Limits::default(), None)
                .unwrap()
                .with_cache_warmup(true),
        );
        let leader = tokio::spawn({
            let scheduler = Arc::clone(&scheduler);
            async move { scheduler.start_agent(AgentSpec::new("same")).await }
        });
        backend.leader_started.notified().await;
        let sibling = tokio::spawn({
            let scheduler = Arc::clone(&scheduler);
            async move { scheduler.start_agent(AgentSpec::new("same")).await }
        });
        tokio::task::yield_now().await;
        assert_eq!(backend.calls.load(Ordering::SeqCst), 1);
        assert!(!sibling.is_finished());
        backend.allow_response.notify_one();
        tokio::time::timeout(TIMEOUT, backend.sibling_started.notified())
            .await
            .unwrap();
        assert_eq!(sibling.await.unwrap().unwrap(), json!("sibling"));
        backend.allow_finish.notify_one();
        assert_eq!(leader.await.unwrap().unwrap(), json!("leader"));
    }

    #[tokio::test(start_paused = true)]
    async fn heartbeat_does_not_release_sibling_until_response() {
        #[derive(Default)]
        struct HeartbeatThenResponse {
            calls: AtomicUsize,
            started: Notify,
            send_heartbeat: Notify,
            send_response: Notify,
            sibling_started: Notify,
        }
        impl AgentBackend for HeartbeatThenResponse {
            fn run(
                &self,
                _spec: AgentSpec,
                events: mpsc::Sender<AgentEvent>,
                _cancel: CancellationToken,
            ) -> BackendFuture<'_, AgentOutcome> {
                Box::pin(async move {
                    if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                        self.started.notify_one();
                        self.send_heartbeat.notified().await;
                        let _ = events.send(AgentEvent::Heartbeat).await;
                        self.send_response.notified().await;
                        let _ = events
                            .send(AgentEvent::Activity {
                                kind: wf_core::ActivityKind::Message,
                                text: "ready".into(),
                                truncated: false,
                            })
                            .await;
                        completed("leader")
                    } else {
                        self.sibling_started.notify_one();
                        completed("sibling")
                    }
                })
            }
        }
        let backend = Arc::new(HeartbeatThenResponse::default());
        let scheduler = Arc::new(
            Scheduler::new(backend.clone(), Limits::default(), None)
                .unwrap()
                .with_cache_warmup(true),
        );
        let leader = tokio::spawn({
            let scheduler = Arc::clone(&scheduler);
            async move { scheduler.start_agent(AgentSpec::new("same")).await }
        });
        backend.started.notified().await;
        let sibling = tokio::spawn({
            let scheduler = Arc::clone(&scheduler);
            async move { scheduler.start_agent(AgentSpec::new("same")).await }
        });
        backend.send_heartbeat.notify_one();
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert!(!sibling.is_finished());
        backend.send_response.notify_one();
        tokio::time::timeout(TIMEOUT, backend.sibling_started.notified())
            .await
            .unwrap();
        assert_eq!(sibling.await.unwrap().unwrap(), json!("sibling"));
        assert_eq!(leader.await.unwrap().unwrap(), json!("leader"));
    }

    #[tokio::test(start_paused = true)]
    async fn five_second_cap_releases_sibling_without_response() {
        #[derive(Default)]
        struct Hanging {
            calls: AtomicUsize,
            started: Notify,
        }
        impl AgentBackend for Hanging {
            fn run(
                &self,
                _spec: AgentSpec,
                _events: mpsc::Sender<AgentEvent>,
                cancel: CancellationToken,
            ) -> BackendFuture<'_, AgentOutcome> {
                Box::pin(async move {
                    if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                        self.started.notify_one();
                        cancel.cancelled().await;
                        AgentOutcome::Stopped
                    } else {
                        completed("sibling")
                    }
                })
            }
        }
        let backend = Arc::new(Hanging::default());
        let scheduler = Arc::new(
            Scheduler::new(backend.clone(), Limits::default(), None)
                .unwrap()
                .with_cache_warmup(true),
        );
        let leader = tokio::spawn({
            let scheduler = Arc::clone(&scheduler);
            async move { scheduler.start_agent(AgentSpec::new("same")).await }
        });
        backend.started.notified().await;
        let sibling = tokio::spawn({
            let scheduler = Arc::clone(&scheduler);
            async move { scheduler.start_agent(AgentSpec::new("same")).await }
        });
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert!(!sibling.is_finished());
        tokio::time::advance(Duration::from_secs(4)).await;
        tokio::task::yield_now().await;
        assert!(!sibling.is_finished());
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_eq!(
            tokio::time::timeout(TIMEOUT, sibling)
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
            json!("sibling")
        );
        leader.abort();
        let _ = leader.await;
    }

    #[tokio::test(start_paused = true)]
    async fn error_releases_waiting_siblings_immediately() {
        #[derive(Default)]
        struct Failing {
            calls: AtomicUsize,
            started: Notify,
            fail_now: Notify,
            sibling_started: Notify,
        }
        impl AgentBackend for Failing {
            fn run(
                &self,
                _spec: AgentSpec,
                _events: mpsc::Sender<AgentEvent>,
                _cancel: CancellationToken,
            ) -> BackendFuture<'_, AgentOutcome> {
                Box::pin(async move {
                    if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                        self.started.notify_one();
                        self.fail_now.notified().await;
                        AgentOutcome::Failed {
                            reason: "boom".into(),
                            kind: FailureKind::Generic,
                            retryable: false,
                        }
                    } else {
                        self.sibling_started.notify_one();
                        completed("sibling")
                    }
                })
            }
        }
        let backend = Arc::new(Failing::default());
        let scheduler = Arc::new(
            Scheduler::new(backend.clone(), Limits::default(), None)
                .unwrap()
                .with_cache_warmup(true),
        );
        let started = tokio::time::Instant::now();
        let leader = tokio::spawn({
            let scheduler = Arc::clone(&scheduler);
            async move { scheduler.start_agent(AgentSpec::new("same")).await }
        });
        backend.started.notified().await;
        let sibling = tokio::spawn({
            let scheduler = Arc::clone(&scheduler);
            async move { scheduler.start_agent(AgentSpec::new("same")).await }
        });
        tokio::task::yield_now().await;
        assert!(!sibling.is_finished());
        backend.fail_now.notify_one();
        tokio::time::timeout(TIMEOUT, backend.sibling_started.notified())
            .await
            .unwrap();
        assert_eq!(sibling.await.unwrap().unwrap(), json!("sibling"));
        assert_eq!(leader.await.unwrap().unwrap(), Value::Null);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test(start_paused = true)]
    async fn stop_and_drop_release_waiting_siblings() {
        #[derive(Default)]
        struct Hanging {
            calls: AtomicUsize,
            started: Notify,
        }
        impl AgentBackend for Hanging {
            fn run(
                &self,
                _spec: AgentSpec,
                _events: mpsc::Sender<AgentEvent>,
                cancel: CancellationToken,
            ) -> BackendFuture<'_, AgentOutcome> {
                Box::pin(async move {
                    if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                        self.started.notify_one();
                        cancel.cancelled().await;
                        AgentOutcome::Stopped
                    } else {
                        completed("sibling")
                    }
                })
            }
        }
        for drop_leader in [false, true] {
            let backend = Arc::new(Hanging::default());
            let scheduler = Arc::new(
                Scheduler::new(backend.clone(), Limits::default(), None)
                    .unwrap()
                    .with_cache_warmup(true),
            );
            let leader = tokio::spawn({
                let scheduler = Arc::clone(&scheduler);
                async move { scheduler.start_agent(AgentSpec::new("same")).await }
            });
            backend.started.notified().await;
            let sibling = tokio::spawn({
                let scheduler = Arc::clone(&scheduler);
                async move { scheduler.start_agent(AgentSpec::new("same")).await }
            });
            tokio::task::yield_now().await;
            if drop_leader {
                leader.abort();
                let _ = leader.await;
            } else {
                scheduler.stop_agent("agent-1").unwrap();
                assert_eq!(leader.await.unwrap().unwrap(), Value::Null);
            }
            assert_eq!(
                tokio::time::timeout(TIMEOUT, sibling)
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap(),
                json!("sibling")
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_sibling_never_holds_the_only_permit() {
        #[derive(Default)]
        struct LeaderFirst {
            calls: AtomicUsize,
            started: Notify,
            release: Notify,
        }
        impl AgentBackend for LeaderFirst {
            fn run(
                &self,
                _spec: AgentSpec,
                events: mpsc::Sender<AgentEvent>,
                _cancel: CancellationToken,
            ) -> BackendFuture<'_, AgentOutcome> {
                Box::pin(async move {
                    if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                        self.started.notify_one();
                        self.release.notified().await;
                        let _ = events
                            .send(AgentEvent::Activity {
                                kind: wf_core::ActivityKind::Message,
                                text: "ready".into(),
                                truncated: false,
                            })
                            .await;
                        completed("leader")
                    } else {
                        completed("sibling")
                    }
                })
            }
        }
        let backend = Arc::new(LeaderFirst::default());
        let limits = Limits {
            max_concurrent: 1,
            ..Limits::default()
        };
        let scheduler = Arc::new(
            Scheduler::new(backend.clone(), limits, None)
                .unwrap()
                .with_cache_warmup(true),
        );
        let leader = tokio::spawn({
            let scheduler = Arc::clone(&scheduler);
            async move { scheduler.start_agent(AgentSpec::new("same")).await }
        });
        let sibling = tokio::spawn({
            let scheduler = Arc::clone(&scheduler);
            async move { scheduler.start_agent(AgentSpec::new("same")).await }
        });
        tokio::time::timeout(TIMEOUT, backend.started.notified())
            .await
            .unwrap();
        backend.release.notify_one();
        assert_eq!(leader.await.unwrap().unwrap(), json!("leader"));
        assert_eq!(sibling.await.unwrap().unwrap(), json!("sibling"));
    }

    #[tokio::test(start_paused = true)]
    async fn ten_compatible_agents_group_and_incompatible_agents_proceed_alone() {
        struct Counting(AtomicUsize, AtomicUsize);
        impl AgentBackend for Counting {
            fn run(
                &self,
                _spec: AgentSpec,
                _events: mpsc::Sender<AgentEvent>,
                _cancel: CancellationToken,
            ) -> BackendFuture<'_, AgentOutcome> {
                Box::pin(async move {
                    let active = self.0.fetch_add(1, Ordering::SeqCst) + 1;
                    self.1.fetch_max(active, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    self.0.fetch_sub(1, Ordering::SeqCst);
                    completed("ok")
                })
            }
        }
        let backend = Arc::new(Counting(AtomicUsize::new(0), AtomicUsize::new(0)));
        let scheduler = Arc::new(
            Scheduler::new(backend.clone(), Limits::default(), None)
                .unwrap()
                .with_cache_warmup(true),
        );
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..10 {
            let scheduler = Arc::clone(&scheduler);
            tasks.spawn(async move { scheduler.start_agent(AgentSpec::new("same")).await });
        }
        while let Some(result) = tasks.join_next().await {
            assert_eq!(result.unwrap().unwrap(), json!("ok"));
        }
        assert!(backend.1.load(Ordering::SeqCst) >= 2);
        assert_eq!(backend.0.load(Ordering::SeqCst), 0);

        let backend = Arc::new(Counting(AtomicUsize::new(0), AtomicUsize::new(0)));
        let scheduler = Arc::new(
            Scheduler::new(backend.clone(), Limits::default(), None)
                .unwrap()
                .with_cache_warmup(true),
        );
        let mut tasks = tokio::task::JoinSet::new();
        for model in ["a", "b"] {
            let scheduler = Arc::clone(&scheduler);
            tasks.spawn(async move {
                let mut spec = AgentSpec::new("same");
                spec.model = Some(model.into());
                scheduler.start_agent(spec).await
            });
        }
        while let Some(result) = tasks.join_next().await {
            assert_eq!(result.unwrap().unwrap(), json!("ok"));
        }
        assert_eq!(backend.1.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn parallel_children_complete_without_deadlock() {
        struct Immediate(AtomicUsize);
        impl AgentBackend for Immediate {
            fn run(
                &self,
                _spec: AgentSpec,
                events: mpsc::Sender<AgentEvent>,
                _cancel: CancellationToken,
            ) -> BackendFuture<'_, AgentOutcome> {
                Box::pin(async move {
                    self.0.fetch_add(1, Ordering::SeqCst);
                    let _ = events
                        .send(AgentEvent::Activity {
                            kind: wf_core::ActivityKind::Message,
                            text: "warm".into(),
                            truncated: false,
                        })
                        .await;
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    completed("ok")
                })
            }
        }
        let backend = Arc::new(Immediate(AtomicUsize::new(0)));
        let limits = Limits {
            max_concurrent: 2,
            ..Limits::default()
        };
        let scheduler = Arc::new(
            Scheduler::new(backend.clone(), limits.clone(), None)
                .unwrap()
                .with_cache_warmup(true),
        );
        let calls = (0..10)
            .map(|_| "() => agent('same')")
            .collect::<Vec<_>>()
            .join(",");
        let script = format!(
            "export const meta={{name:'warmup',description:'test'}};
             return await parallel([{calls}]);"
        );
        let output = crate::run_workflow(
            crate::RunInput {
                root_identity: None,
                script: crate::parse_script(&script).unwrap(),
                args: Value::Null,
                budget_total: None,
                limits,
            },
            scheduler,
        )
        .await;
        assert!(
            matches!(output.status, crate::RunStatus::Completed),
            "{:?}",
            output.status
        );
        assert_eq!(output.result.as_array().unwrap().len(), 10);
        assert_eq!(backend.0.load(Ordering::SeqCst), 10);
    }

    #[tokio::test(start_paused = true)]
    async fn groups_are_isolated_per_scheduler() {
        #[derive(Default)]
        struct Split {
            calls: AtomicUsize,
            started: Notify,
        }
        impl AgentBackend for Split {
            fn run(
                &self,
                _spec: AgentSpec,
                _events: mpsc::Sender<AgentEvent>,
                cancel: CancellationToken,
            ) -> BackendFuture<'_, AgentOutcome> {
                Box::pin(async move {
                    if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                        self.started.notify_one();
                        cancel.cancelled().await;
                        AgentOutcome::Stopped
                    } else {
                        completed("other scheduler")
                    }
                })
            }
        }
        let backend = Arc::new(Split::default());
        let first = Arc::new(
            Scheduler::new(backend.clone(), Limits::default(), None)
                .unwrap()
                .with_cache_warmup(true),
        );
        let second = Arc::new(
            Scheduler::new(backend.clone(), Limits::default(), None)
                .unwrap()
                .with_cache_warmup(true),
        );
        let leader = tokio::spawn({
            let first = Arc::clone(&first);
            async move { first.start_agent(AgentSpec::new("same")).await }
        });
        backend.started.notified().await;
        assert_eq!(
            tokio::time::timeout(TIMEOUT, second.start_agent(AgentSpec::new("same")))
                .await
                .unwrap()
                .unwrap(),
            json!("other scheduler")
        );
        leader.abort();
        let _ = leader.await;
    }

    #[tokio::test(start_paused = true)]
    async fn direct_group_manager_releases_on_drop_and_cancellation() {
        let groups = Arc::new(WarmupGroups::new());
        let cancel = CancellationToken::new();
        let scope = CancellationToken::new();
        let Admission::Guard(guard) = groups.acquire("k".into(), &cancel, &scope).await.unwrap()
        else {
            panic!("expected leader guard");
        };
        let waiting = tokio::spawn({
            let groups = Arc::clone(&groups);
            let cancel = cancel.clone();
            let scope = scope.clone();
            async move { groups.acquire("k".into(), &cancel, &scope).await }
        });
        tokio::task::yield_now().await;
        drop(guard);
        assert!(matches!(
            waiting.await.unwrap().unwrap(),
            Admission::Proceed
        ));

        let Admission::Guard(guard) = groups.acquire("k".into(), &cancel, &scope).await.unwrap()
        else {
            panic!("expected leader guard");
        };
        scope.cancel();
        assert!(matches!(
            groups.acquire("k".into(), &cancel, &scope).await.unwrap(),
            Admission::Stopped
        ));
        drop(guard);
    }
}
