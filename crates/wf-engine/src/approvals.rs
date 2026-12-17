use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{oneshot, watch},
    time::Instant,
};
use tokio_util::sync::CancellationToken;
use wf_core::{
    ApprovalDecision, ApprovalHandler, ApprovalRequest, BackendFuture, EventSink, RunEvent,
};

pub struct ApprovalGate {
    interactive: bool,
    timeout: Duration,
    sink: Arc<dyn EventSink>,
    state: Mutex<State>,
    leases_changed: watch::Sender<()>,
}

#[derive(Default)]
struct State {
    leases: BTreeMap<String, Instant>,
    pending: BTreeMap<String, Pending>,
    granted: BTreeSet<(String, String)>,
}

struct Pending {
    deadline: Instant,
    decision: oneshot::Sender<ApprovalDecision>,
    allow_for_agent: bool,
}

impl fmt::Debug for ApprovalGate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ApprovalGate")
            .field("interactive", &self.interactive)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl ApprovalGate {
    #[must_use]
    pub fn new(interactive: bool, timeout: Duration, sink: Arc<dyn EventSink>) -> Self {
        Self {
            interactive,
            timeout: timeout.min(Duration::from_secs(600)),
            sink,
            state: Mutex::default(),
            leases_changed: watch::channel(()).0,
        }
    }

    /// # Errors
    /// Reports an invalid heartbeat or a full lease table.
    pub fn register(&self, client: String, ttl: u64) -> Result<(), String> {
        if client.is_empty()
            || client.len() > 80
            || ttl > 15
            || !client
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err("invalid interactive client ID or lease duration".into());
        }
        let mut state = self.state.lock().map_err(|_| "approval state poisoned")?;
        let now = Instant::now();
        state.leases.retain(|_, expiry| *expiry > now);
        if state.leases.is_empty() {
            state.pending.clear();
            state.granted.clear();
        }
        if ttl == 0 {
            if state.leases.remove(&client).is_some() {
                state.pending.clear();
                state.granted.clear();
            }
        } else {
            if !state.leases.is_empty() && !state.leases.contains_key(&client) {
                return Err("another interactive client owns approvals".into());
            }
            state.leases.insert(client, now + Duration::from_secs(ttl));
        }
        drop(state);
        self.leases_changed.send_replace(());
        Ok(())
    }

    /// # Errors
    /// Reports an expired or unsupported response.
    pub fn respond(
        &self,
        client: &str,
        id: &str,
        decision: ApprovalDecision,
    ) -> Result<(), String> {
        if matches!(&decision, ApprovalDecision::Deny { reason: Some(reason) } if reason.len() > 512)
        {
            return Err("approval denial reason exceeds 512 bytes".into());
        }
        let mut state = self.state.lock().map_err(|_| "approval state poisoned")?;
        let now = Instant::now();
        if state.leases.get(client).is_none_or(|expiry| *expiry <= now) {
            return Err("interactive client lease expired".into());
        }
        let pending = state
            .pending
            .get(id)
            .filter(|pending| pending.deadline > now)
            .ok_or("approval request is no longer pending")?;
        if decision == ApprovalDecision::ApproveForAgent && !pending.allow_for_agent {
            return Err("this command requires a one-time decision".into());
        }
        let pending = state
            .pending
            .remove(id)
            .ok_or("approval request is no longer pending")?;
        pending
            .decision
            .send(decision)
            .map_err(|_| "approval request is no longer pending".into())
    }

    fn prepare(
        &self,
        request: &ApprovalRequest,
        id: &str,
        deadline: Instant,
    ) -> Result<oneshot::Receiver<ApprovalDecision>, ApprovalDecision> {
        if let Some(reason) = &request.blocked {
            return Err(ApprovalDecision::deny(reason));
        }
        if !self.interactive {
            return Err(ApprovalDecision::deny("interactive approvals are disabled"));
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| ApprovalDecision::deny("approval state unavailable"))?;
        if state.expiry(Instant::now()).is_none() {
            return Err(ApprovalDecision::deny("no interactive client is connected"));
        }
        if request.reuse_key.as_ref().is_some_and(|key| {
            state
                .granted
                .contains(&(request.agent_id.clone(), key.clone()))
        }) {
            return Err(ApprovalDecision::ApproveForAgent);
        }
        if state.pending.len() >= 64 {
            return Err(ApprovalDecision::deny("pending approval limit reached"));
        }
        let (decision, receive) = oneshot::channel();
        state.pending.insert(
            id.into(),
            Pending {
                deadline,
                decision,
                allow_for_agent: request.reuse_key.is_some(),
            },
        );
        Ok(receive)
    }

    async fn wait(
        &self,
        mut response: oneshot::Receiver<ApprovalDecision>,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> ApprovalDecision {
        let mut leases = self.leases_changed.subscribe();
        loop {
            let expiry = self
                .state
                .lock()
                .ok()
                .and_then(|state| state.expiry(Instant::now()));
            let Some(expiry) = expiry else {
                return ApprovalDecision::deny("interactive clients disconnected");
            };
            tokio::select! {
                biased;
                () = cancel.cancelled() => return ApprovalDecision::deny("agent cancelled"),
                () = tokio::time::sleep_until(deadline) => return ApprovalDecision::deny("interactive approval timed out"),
                _ = leases.changed() => {}
                () = tokio::time::sleep_until(expiry) => {}
                response = &mut response => return response.unwrap_or_else(|_| ApprovalDecision::deny("approval no longer pending")),
            }
        }
    }

    async fn decide(
        &self,
        request: ApprovalRequest,
        cancel: CancellationToken,
    ) -> ApprovalDecision {
        let id = uuid::Uuid::new_v4().to_string();
        let deadline = Instant::now() + self.timeout;
        let pending = if cancel.is_cancelled() {
            Err(ApprovalDecision::deny("agent cancelled"))
        } else {
            self.prepare(&request, &id, deadline)
        };
        let recorded = self
            .sink
            .emit_async(RunEvent::ApprovalRequested {
                request_id: id.clone(),
                agent_id: request.agent_id.clone(),
                kind: request.kind,
                summary: request.summary,
                expires_in_secs: if pending.is_ok() {
                    self.timeout.as_secs()
                } else {
                    0
                },
                allow_for_agent: request.reuse_key.is_some(),
            })
            .await;
        let decision = match (recorded, pending) {
            (Ok(()), Ok(response)) => self.wait(response, deadline, &cancel).await,
            (Ok(()), Err(decision)) => decision,
            (Err(_), _) => ApprovalDecision::deny("cannot log approval request"),
        };
        let decision = if cancel.is_cancelled() {
            ApprovalDecision::deny("agent cancelled")
        } else {
            decision
        };
        if let Ok(mut state) = self.state.lock() {
            state.pending.remove(&id);
        }
        if self
            .sink
            .emit_async(RunEvent::ApprovalResolved {
                request_id: id,
                agent_id: request.agent_id.clone(),
                decision: decision.clone(),
            })
            .await
            .is_err()
        {
            return ApprovalDecision::deny("cannot log approval decision");
        }
        if decision == ApprovalDecision::ApproveForAgent
            && let Some(key) = request.reuse_key
            && let Ok(mut state) = self.state.lock()
            && state.granted.len() < 4096
        {
            state.granted.insert((request.agent_id, key));
        }
        decision
    }
}

impl State {
    fn expiry(&self, now: Instant) -> Option<Instant> {
        self.leases
            .values()
            .copied()
            .filter(|expiry| *expiry > now)
            .max()
    }
}

impl ApprovalHandler for ApprovalGate {
    fn enabled(&self) -> bool {
        self.interactive
    }

    fn review(
        &self,
        request: ApprovalRequest,
        cancel: CancellationToken,
    ) -> BackendFuture<'_, ApprovalDecision> {
        Box::pin(self.decide(request, cancel))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use wf_core::RunEvent;

    #[derive(Default)]
    struct Events {
        entries: Mutex<Vec<RunEvent>>,
        seen: tokio::sync::Notify,
    }
    impl EventSink for Events {
        fn emit(&self, event: &RunEvent) -> Result<(), String> {
            self.entries.lock().unwrap().push(event.clone());
            self.seen.notify_one();
            Ok(())
        }
    }

    fn request() -> ApprovalRequest {
        ApprovalRequest {
            agent_id: "agent-1".into(),
            kind: "command".into(),
            summary: "git status".into(),
            reuse_key: Some("git status in the workflow directory".into()),
            blocked: None,
        }
    }

    #[tokio::test]
    async fn approval_request_resolved_via_control_channel_unblocks_agent_turn() {
        let events = Arc::new(Events::default());
        let gate = Arc::new(ApprovalGate::new(
            true,
            Duration::from_secs(5),
            events.clone(),
        ));
        gate.register("operator".into(), 15).unwrap();
        let awaiting = tokio::spawn({
            let gate = gate.clone();
            async move { gate.review(request(), CancellationToken::new()).await }
        });
        tokio::time::timeout(Duration::from_millis(500), events.seen.notified())
            .await
            .unwrap();
        let id = match &events.entries.lock().unwrap()[0] {
            RunEvent::ApprovalRequested { request_id, .. } => request_id.clone(),
            other => panic!("unexpected event: {other:?}"),
        };
        assert!(gate.register("other".into(), 15).is_err());
        assert!(
            gate.respond("other", &id, ApprovalDecision::ApproveOnce)
                .is_err()
        );
        gate.respond("operator", &id, ApprovalDecision::ApproveOnce)
            .unwrap();
        assert_eq!(awaiting.await.unwrap(), ApprovalDecision::ApproveOnce);
        assert!(matches!(
            events.entries.lock().unwrap().last(),
            Some(RunEvent::ApprovalResolved {
                decision: ApprovalDecision::ApproveOnce,
                ..
            })
        ));
        assert!(
            gate.respond("operator", &id, ApprovalDecision::ApproveOnce)
                .is_err()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn approval_request_denies_fail_closed_on_timeout_or_headless_mode() {
        let events = Arc::new(Events::default());
        let gate = ApprovalGate::new(true, Duration::from_secs(2), events.clone());
        let decision = gate.review(request(), CancellationToken::new()).await;
        assert!(
            matches!(decision, ApprovalDecision::Deny { reason:Some(reason) } if reason.contains("no interactive"))
        );
        gate.register("operator".into(), 15).unwrap();
        let decision = gate.review(request(), CancellationToken::new()).await;
        assert!(
            matches!(decision, ApprovalDecision::Deny { reason:Some(reason) } if reason.contains("timed out"))
        );
        gate.register("operator".into(), 1).unwrap();
        let decision = gate.review(request(), CancellationToken::new()).await;
        assert!(
            matches!(decision, ApprovalDecision::Deny { reason:Some(reason) } if reason.contains("disconnected"))
        );
        assert_eq!(events.entries.lock().unwrap().len(), 6);
    }
}
