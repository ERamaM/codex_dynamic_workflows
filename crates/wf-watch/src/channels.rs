//! Durable destination-bound channel subscriptions and outbox.
mod model;
mod ops;
mod storage;
mod validate;

use serde_json::Value;
use std::path::Path;

/// Dispatch one synchronous channel request against an isolated
/// owner/project/session store. Actions are stored opaquely for the host and
/// never executed here.
///
/// # Errors
/// Rejects invalid roots, projects, identifiers, requests, links, unsafe
/// permissions, lock contention, expired/revoked subscriptions and corrupt or
/// oversized durable state.
pub fn dispatch(
    root: &Path,
    owner: &str,
    project: &Path,
    session: &str,
    req: &Value,
    now_ms: u64,
) -> Result<Value, String> {
    let scope = storage::Scope::open(root, owner, project, session)?;
    let _lock = storage::StoreLock::acquire(&scope)?;
    let mut state = storage::load(&scope)?;
    let now_ms = now_ms.max(state.clock_ms);
    let expired = state
        .subscriptions
        .values()
        .any(|s| s.expires_at > state.clock_ms && s.expires_at <= now_ms);
    let (response, changed) = ops::apply(&mut state, req, now_ms)?;
    if changed || expired {
        state.clock_ms = now_ms;
        storage::save(&scope, &state)?;
    }
    Ok(response)
}
