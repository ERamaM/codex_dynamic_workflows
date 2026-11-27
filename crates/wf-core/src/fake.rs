//! Deterministic backend for tests; never starts a process or accesses the network.
use crate::{AgentBackend, AgentEvent, AgentOutcome, AgentSpec};
use std::{
    collections::VecDeque,
    future::Future,
    pin::Pin,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub struct FakePlan {
    pub delay: Duration,
    pub events: Vec<AgentEvent>,
    pub outcome: AgentOutcome,
}

#[derive(Debug)]
pub struct FakeBackend {
    plans: Mutex<VecDeque<FakePlan>>,
    requests: Mutex<Vec<AgentSpec>>,
    active: AtomicUsize,
    max_active: AtomicUsize,
}

struct Active<'a>(&'a AtomicUsize);
impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl FakeBackend {
    #[must_use]
    pub fn new(plans: Vec<FakePlan>) -> Self {
        Self {
            plans: Mutex::new(plans.into()),
            requests: Mutex::new(vec![]),
            active: AtomicUsize::new(0),
            max_active: AtomicUsize::new(0),
        }
    }
    /// # Errors
    /// Returns an error if a previous test poisoned the request lock.
    pub fn requests(&self) -> Result<Vec<AgentSpec>, String> {
        self.requests
            .lock()
            .map(|v| v.clone())
            .map_err(|_| "fake request lock poisoned".into())
    }
    #[must_use]
    pub fn active(&self) -> usize {
        self.active.load(Ordering::SeqCst)
    }
    #[must_use]
    pub fn max_active(&self) -> usize {
        self.max_active.load(Ordering::SeqCst)
    }
}

impl AgentBackend for FakeBackend {
    fn run(
        &self,
        spec: AgentSpec,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = AgentOutcome> + Send + '_>> {
        Box::pin(async move {
            let plan = match self.plans.lock() {
                Ok(mut plans) => plans.pop_front(),
                Err(_) => None,
            };
            let Some(plan) = plan else {
                return AgentOutcome::Failed {
                    reason: "fake plan missing or poisoned".into(),
                    kind: crate::FailureKind::Generic,
                    retryable: false,
                };
            };
            match self.requests.lock() {
                Ok(mut requests) => requests.push(spec),
                Err(_) => {
                    return AgentOutcome::Failed {
                        reason: "fake request lock poisoned".into(),
                        kind: crate::FailureKind::Generic,
                        retryable: false,
                    };
                }
            }
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_active.fetch_max(active, Ordering::SeqCst);
            let _active = Active(&self.active);
            for event in plan.events {
                tokio::select! {()=cancel.cancelled()=>return AgentOutcome::Stopped,result=events.send(event)=>if result.is_err(){return AgentOutcome::Stopped;}}
            }
            tokio::select! {()=cancel.cancelled()=>AgentOutcome::Stopped,()=tokio::time::sleep(plan.delay)=>plan.outcome}
        })
    }
}
