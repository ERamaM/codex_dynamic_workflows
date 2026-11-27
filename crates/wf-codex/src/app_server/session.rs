use super::{Client, OpenThread, TurnInput, failure, run_turn, unsubscribe};
use serde_json::Value;
use tokio::sync::{Mutex, mpsc};
use tokio_util::sync::CancellationToken;
use wf_core::{AgentEvent, AgentOutcome, AgentSession, BackendFuture, TokenUsage, WorktreeInfo};

pub(super) struct Session {
    client: Client,
    thread: OpenThread,
    state: Mutex<State>,
}

struct State {
    usage: TokenUsage,
    worktree: Option<crate::Worktree>,
    closed: bool,
}

impl Session {
    pub(super) fn new(
        client: Client,
        thread: OpenThread,
        worktree: Option<crate::Worktree>,
    ) -> Self {
        Self {
            client,
            thread,
            state: Mutex::new(State {
                usage: TokenUsage::default(),
                worktree,
                closed: false,
            }),
        }
    }
}

impl AgentSession for Session {
    fn send(
        &self,
        prompt: String,
        schema: Option<Value>,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
    ) -> BackendFuture<'_, AgentOutcome> {
        Box::pin(async move {
            let mut state = self.state.lock().await;
            if state.closed {
                return failure("app-server session is closed".into());
            }
            let _ = events.send(self.thread.started()).await;
            run_turn(
                &self.client,
                &self.thread,
                TurnInput { prompt, schema },
                &events,
                &cancel,
                &mut state.usage,
            )
            .await
            .unwrap_or_else(failure)
        })
    }

    fn close(&self) -> BackendFuture<'_, Result<(), String>> {
        Box::pin(async move { self.finish(false).await.map(|_| ()) })
    }

    fn finish(&self, successful: bool) -> BackendFuture<'_, Result<Option<WorktreeInfo>, String>> {
        Box::pin(async move {
            let mut state = self.state.lock().await;
            if state.closed {
                return Ok(None);
            }
            state.closed = true;
            let closed = unsubscribe(&self.client, &self.thread.id).await;
            let inspected = if let Some(worktree) = state.worktree.take() {
                tokio::task::spawn_blocking(move || worktree.finish_attempt(successful))
                    .await
                    .map_err(|error| error.to_string())?
                    .map(Some)
            } else {
                Ok(None)
            };
            closed.and(inspected)
        })
    }
}
