use crate::{
    AgentReport, EngineHost, HostError,
    race::RaceScopes,
    runtime::{fatal_host_error, host_call, host_error, script_request},
};
use rquickjs::{Ctx, Function, prelude::Async};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, atomic::AtomicUsize},
};
use tokio_util::sync::CancellationToken;
use wf_core::{BackendFuture, SandboxMode};

/// A conversation scoped to one workflow VM.
pub trait EngineSession: Send + Sync {
    fn send(
        &self,
        prompt: String,
        schema: Option<Value>,
        scope: CancellationToken,
    ) -> BackendFuture<'_, Result<AgentReport, HostError>>;

    fn close(&self, successful: bool) -> BackendFuture<'_, Result<Value, HostError>>;
}

#[derive(Default)]
pub(crate) struct Registry {
    state: Mutex<RegistryState>,
}

#[derive(Default)]
struct RegistryState {
    next: u32,
    active: BTreeMap<u32, Arc<dyn EngineSession>>,
}

impl Registry {
    fn insert(&self, session: Arc<dyn EngineSession>) -> Result<u32, HostError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| HostError::Fatal("agent session registry poisoned".into()))?;
        if state.active.len() >= 4096 {
            return Err(HostError::Catchable("too many open agent sessions".into()));
        }
        let id = state
            .next
            .checked_add(1)
            .ok_or_else(|| HostError::Fatal("agent session ID exhausted".into()))?;
        state.next = id;
        state.active.insert(id, session);
        Ok(id)
    }

    fn get(&self, id: u32, remove: bool) -> Result<Option<Arc<dyn EngineSession>>, HostError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| HostError::Fatal("agent session registry poisoned".into()))?;
        Ok(if remove {
            state.active.remove(&id)
        } else {
            state.active.get(&id).cloned()
        })
    }

    pub(crate) async fn finish(&self, result: Result<Value, String>) -> Result<Value, String> {
        let cleanup = self.close_all(result.is_ok()).await;
        result.and_then(|value| cleanup.map(|()| value))
    }

    async fn close_all(&self, successful: bool) -> Result<(), String> {
        let active = std::mem::take(
            &mut self
                .state
                .lock()
                .map_err(|_| "agent session registry poisoned")?
                .active,
        );
        let mut pending = active.into_values();
        let mut tasks = tokio::task::JoinSet::new();
        let mut failure = None;
        for _ in 0..16 {
            if let Some(session) = pending.next() {
                tasks.spawn(async move { session.close(successful).await });
            }
        }
        while let Some(result) = tasks.join_next().await {
            match result {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => {
                    failure.get_or_insert(error.message());
                }
                Err(error) => {
                    failure.get_or_insert_with(|| error.to_string());
                }
            }
            if let Some(session) = pending.next() {
                tasks.spawn(async move { session.close(successful).await });
            }
        }
        failure.map_or(Ok(()), Err)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Turn {
    prompt: String,
    schema: Option<Value>,
}

async fn invoke(
    host: Arc<dyn EngineHost>,
    registry: &Registry,
    ceiling: SandboxMode,
    scope: CancellationToken,
    id: u32,
    encoded: &str,
) -> Result<Value, HostError> {
    if id == 0 {
        let request = script_request(encoded, ceiling).map_err(HostError::Catchable)?;
        let session = host.open_session(request).await?;
        return registry.insert(session).map(|id| json!(id));
    }
    if encoded == "null" {
        let Some(session) = registry.get(id, false)? else {
            return Ok(Value::Null);
        };
        let outcome = session.close(true).await;
        registry.get(id, true)?;
        return outcome;
    }
    let session = registry
        .get(id, false)?
        .ok_or_else(|| HostError::Catchable("agent session is closed".into()))?;
    let turn: Turn =
        serde_json::from_str(encoded).map_err(|error| HostError::Catchable(error.to_string()))?;
    let cancellation = host.workflow_stop_token();
    let cancel = scope.child_token();
    let _cancel_on_drop = cancel.clone().drop_guard();
    // A JS promise can be abandoned before completion. The owned task observes
    // the drop signal and finishes backend interruption before close takes the turn lock.
    let mut send = tokio::spawn({
        let cancel = cancel.clone();
        async move { session.send(turn.prompt, turn.schema, cancel).await }
    });
    let result = tokio::select! {
        biased;
        () = cancellation.cancelled() => { cancel.cancel(); send.await },
        result = &mut send => result,
    };
    result
        .map_err(|error| HostError::Fatal(error.to_string()))?
        .map(AgentReport::into_legacy)
}

pub(crate) fn bind(
    ctx: &Ctx<'_>,
    host: Arc<dyn EngineHost>,
    ceiling: SandboxMode,
    scopes: Arc<RaceScopes>,
    errors: Arc<AtomicUsize>,
    fatal: Arc<Mutex<Option<String>>>,
    registry: Arc<Registry>,
) -> rquickjs::Result<()> {
    let function = Function::new(
        ctx.clone(),
        Async(move |id: u32, group: u32, encoded: String| {
            let host = host.clone();
            let errors = errors.clone();
            let fatal = fatal.clone();
            let registry = registry.clone();
            let scope = scopes.enter(group);
            async move {
                host_call(&errors, async move {
                    let scope = scope.map_err(host_error)?;
                    let result = invoke(
                        host.clone(),
                        &registry,
                        ceiling,
                        scope.token(),
                        id,
                        &encoded,
                    )
                    .await;
                    if scope.cancelled() && !matches!(result, Err(HostError::Fatal(_))) {
                        return Err(host_error("race branch cancelled"));
                    }
                    match result {
                        Ok(value) => Ok((value, true)),
                        Err(HostError::Catchable(error)) => Err(host_error(error)),
                        Err(HostError::Fatal(error)) => {
                            Err(fatal_host_error(host.as_ref(), &fatal, error))
                        }
                    }
                })
                .await
            }
        }),
    )?;
    ctx.globals().set("__wfSession", function)
}
