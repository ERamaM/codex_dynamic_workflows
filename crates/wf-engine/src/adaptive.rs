//! RAII slots for in-flight backend attempts, with AIMD pressure control.
use std::sync::{Arc, Mutex};
use tokio::{sync::Notify, time::Instant};

#[derive(Debug)]
struct State {
    active: usize,
    limit: usize,
    max: usize,
    success_streak: u8,
    last_reduction: Option<Instant>,
}

#[derive(Debug)]
pub(crate) struct AdaptiveLimiter {
    state: Mutex<State>,
    changed: Notify,
}

impl AdaptiveLimiter {
    pub(crate) fn new(limit: usize) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                active: 0,
                limit,
                max: limit,
                success_streak: 0,
                last_reduction: None,
            }),
            changed: Notify::new(),
        })
    }

    pub(crate) async fn acquire(self: &Arc<Self>) -> Result<Permit, String> {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            {
                let mut state = self
                    .state
                    .lock()
                    .map_err(|_| "adaptive limit lock poisoned")?;
                if state.active < state.limit {
                    state.active += 1;
                    return Ok(Permit(self.clone()));
                }
            }
            changed.await;
        }
    }

    pub(crate) fn reduce(&self) -> Result<Option<(usize, usize)>, String> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "adaptive limit lock poisoned")?;
        let now = Instant::now();
        state.success_streak = 0;
        if state
            .last_reduction
            .is_some_and(|at| now.duration_since(at) < std::time::Duration::from_secs(1))
        {
            return Ok(None);
        }
        state.last_reduction = Some(now);
        let before = state.limit;
        state.limit = (before / 2).max(1);
        Ok(Some((before, state.limit)))
    }

    pub(crate) fn complete(&self) -> Result<Option<(usize, usize)>, String> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "adaptive limit lock poisoned")?;
        if state.limit == state.max {
            return Ok(None);
        }
        state.success_streak += 1;
        if state.success_streak < 2 {
            return Ok(None);
        }
        state.success_streak = 0;
        let before = state.limit;
        state.limit += 1;
        self.changed.notify_waiters();
        Ok(Some((before, state.limit)))
    }
}

#[derive(Debug)]
pub(crate) struct Permit(Arc<AdaptiveLimiter>);

impl Drop for Permit {
    fn drop(&mut self) {
        if let Ok(mut state) = self.0.state.lock() {
            state.active -= 1;
        }
        self.0.changed.notify_waiters();
    }
}
