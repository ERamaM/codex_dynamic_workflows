use super::{ConversationTurn, Scheduler};
use crate::{AgentReport, EngineHost, EngineSession, HostError};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fmt::Write, sync::Arc};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use wf_core::{AgentKey, AgentSession, AgentSpec, BackendFuture, agent_key};

const REPLAY_PREFIX_MAX_BYTES: usize = 128 * 1024;

struct Conversation {
    scheduler: Arc<Scheduler>,
    spec: AgentSpec,
    key: AgentKey,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    index: u32,
    predecessor: String,
    thread: Option<Box<dyn AgentSession>>,
    replayed: Vec<String>,
    replayed_bytes: usize,
    failed: bool,
    closed: bool,
}

pub(super) fn open(
    scheduler: Arc<Scheduler>,
    spec: AgentSpec,
) -> Result<Arc<dyn EngineSession>, HostError> {
    if !scheduler.backend.capabilities().sessions {
        return Err(HostError::Catchable(
            "backend does not support agent sessions".into(),
        ));
    }
    if spec.schema.is_some() {
        return Err(HostError::Catchable(
            "provide schema in session.send options".into(),
        ));
    }
    let key = {
        let mut state = scheduler
            .state
            .lock()
            .map_err(|_| HostError::Fatal("scheduler lock poisoned".into()))?;
        let occurrence = state
            .session_occurrences
            .entry(agent_key(&spec, 0))
            .or_default();
        let key = agent_key(&spec, *occurrence);
        *occurrence = occurrence
            .checked_add(1)
            .ok_or_else(|| HostError::Fatal("agent session occurrence exhausted".into()))?;
        key
    };
    Ok(Arc::new(Conversation {
        scheduler,
        spec,
        key,
        state: Mutex::default(),
    }))
}

impl State {
    fn restore(&self) -> Result<Option<String>, String> {
        if self.replayed_bytes > REPLAY_PREFIX_MAX_BYTES {
            return Err("replayed agent session exceeds the 128 KiB transcript limit".into());
        }
        Ok((!self.replayed.is_empty()).then(|| {
            format!(
                "Continue the prior conversation recorded below. Each JSON line contains a prior user prompt and its assistant reply.\n{}",
                self.replayed.join("\n")
            )
        }))
    }

    fn advance(&mut self, spec: &AgentSpec, report: &AgentReport) {
        let (reply, reused) = report.conversation_reply();
        let line = json!({"prompt":spec.prompt, "reply":reply}).to_string();
        let mut hash = Sha256::new();
        hash.update(self.predecessor.as_bytes());
        hash.update(agent_key(spec, 0).0.as_bytes());
        hash.update(line.as_bytes());
        self.predecessor.clear();
        for byte in hash.finalize() {
            let _ = write!(self.predecessor, "{byte:02x}");
        }
        if reused {
            self.replayed_bytes = self.replayed_bytes.saturating_add(line.len() + 1);
            if self.replayed_bytes <= REPLAY_PREFIX_MAX_BYTES {
                self.replayed.push(line);
            }
        } else if self.thread.is_some() {
            self.replayed.clear();
            self.replayed_bytes = 0;
        }
        self.failed |= reply.is_none();
    }
}

impl EngineSession for Conversation {
    fn send(
        &self,
        prompt: String,
        schema: Option<Value>,
        scope: CancellationToken,
    ) -> BackendFuture<'_, Result<AgentReport, HostError>> {
        Box::pin(async move {
            let mut state = tokio::select! {
                biased;
                () = scope.cancelled() => return Ok(AgentReport::stopped()),
                state = self.state.lock() => state,
            };
            if state.closed {
                return Err(HostError::Catchable("agent session is closed".into()));
            }
            let spec = AgentSpec {
                prompt,
                schema,
                ..self.spec.clone()
            };
            let index = state
                .index
                .checked_add(1)
                .ok_or_else(|| HostError::Fatal("agent session index exhausted".into()))?;
            let key = format!("{}:{index}:{}", self.key.0, state.predecessor);
            let reusable = state.thread.is_none() && !state.failed;
            let restore = state.restore();
            let report = self
                .scheduler
                .agent_turn(
                    spec.clone(),
                    scope,
                    Some(ConversationTurn {
                        key: &key,
                        session: &mut state.thread,
                        reusable,
                        restore,
                    }),
                )
                .await
                .map_err(|reason| self.error(reason))?;
            state.index = index;
            state.advance(&spec, &report);
            Ok(report)
        })
    }

    fn close(&self, successful: bool) -> BackendFuture<'_, Result<Value, HostError>> {
        Box::pin(async move {
            let mut state = self.state.lock().await;
            state.closed = true;
            let Some(session) = state.thread.take() else {
                return Ok(Value::Null);
            };
            let worktree = session
                .finish(successful && !state.failed)
                .await
                .map_err(HostError::Catchable)?;
            if let Some(worktree) = worktree {
                let projected = crate::agent_result::worktree_output(&worktree);
                self.scheduler
                    .remember_worktree(&wf_core::AgentOutcome::Completed {
                        text: String::new(),
                        value: None,
                        worktree: Some(worktree),
                    })
                    .map_err(|reason| self.error(reason))?;
                Ok(projected)
            } else {
                Ok(Value::Null)
            }
        })
    }
}

impl Conversation {
    fn error(&self, reason: String) -> HostError {
        self.scheduler
            .failure()
            .map_or(HostError::Catchable(reason), HostError::Fatal)
    }
}
