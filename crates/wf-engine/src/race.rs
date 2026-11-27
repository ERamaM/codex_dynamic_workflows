use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub(crate) struct RaceScopes {
    state: Mutex<(u32, BTreeMap<u32, Arc<Branch>>)>,
}

struct Branch {
    cancellation: CancellationToken,
    active: AtomicUsize,
    idle: Notify,
}

pub(crate) struct ScopedCall(Option<Arc<Branch>>);

impl ScopedCall {
    pub(crate) fn token(&self) -> CancellationToken {
        self.0
            .as_ref()
            .map_or_else(CancellationToken::new, |branch| branch.cancellation.clone())
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|branch| branch.cancellation.is_cancelled())
    }
}

impl Drop for ScopedCall {
    fn drop(&mut self) {
        if let Some(branch) = &self.0
            && branch.active.fetch_sub(1, Ordering::AcqRel) == 1
        {
            branch.idle.notify_one();
        }
    }
}

impl RaceScopes {
    pub(crate) fn create(&self, parent: u32) -> Result<u32, String> {
        let mut state = self.state.lock().map_err(|_| "race scope lock poisoned")?;
        if state.1.len() >= 4096 {
            return Err("too many active race branches".into());
        }
        let cancellation = if parent == 0 {
            CancellationToken::new()
        } else {
            state
                .1
                .get(&parent)
                .ok_or("race branch no longer active")?
                .cancellation
                .child_token()
        };
        let id = state.0.checked_add(1).ok_or("race branch id exhausted")?;
        state.0 = id;
        state.1.insert(
            id,
            Arc::new(Branch {
                cancellation,
                active: AtomicUsize::new(0),
                idle: Notify::new(),
            }),
        );
        Ok(id)
    }

    pub(crate) fn enter(&self, id: u32) -> Result<ScopedCall, String> {
        if id == 0 {
            return Ok(ScopedCall(None));
        }
        let state = self.state.lock().map_err(|_| "race scope lock poisoned")?;
        let branch = state.1.get(&id).ok_or("race branch no longer active")?;
        if branch.cancellation.is_cancelled() {
            return Err("race branch cancelled".into());
        }
        branch.active.fetch_add(1, Ordering::AcqRel);
        Ok(ScopedCall(Some(branch.clone())))
    }

    pub(crate) fn cancel(&self, id: u32) {
        if let Ok(state) = self.state.lock()
            && let Some(branch) = state.1.get(&id)
        {
            branch.cancellation.cancel();
        }
    }

    pub(crate) async fn drain(&self, id: u32) -> Result<(), String> {
        let branch = self
            .state
            .lock()
            .map_err(|_| "race scope lock poisoned")?
            .1
            .remove(&id);
        if let Some(branch) = branch {
            branch.cancellation.cancel();
            while branch.active.load(Ordering::Acquire) != 0 {
                branch.idle.notified().await;
            }
        }
        Ok(())
    }
}
