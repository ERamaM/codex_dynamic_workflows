use super::{Client, OpenThread, failure, run_turn, unsubscribe};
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
        turn: wf_core::AgentTurn,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
    ) -> BackendFuture<'_, AgentOutcome> {
        Box::pin(async move {
            let mut state = self.state.lock().await;
            if state.closed {
                return failure("app-server session is closed".into());
            }
            let start = if turn.model == self.thread.requested_model
                && turn.effort == self.thread.requested_effort
            {
                self.thread.started()
            } else {
                AgentEvent::Started {
                    session_id: Some(self.thread.id.clone()),
                    effective_model: None,
                    effective_effort: None,
                }
            };
            let _ = events.send(start).await;
            let mut steering = None;
            run_turn(
                &self.client,
                &self.thread,
                turn,
                &events,
                &cancel,
                &mut state.usage,
                &mut steering,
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
            if let Err(error) = unsubscribe(&self.client, &self.thread.id).await {
                eprintln!("{error}");
            }
            if let Some(worktree) = state.worktree.take() {
                tokio::task::spawn_blocking(move || worktree.finish_attempt(successful))
                    .await
                    .map_err(|error| error.to_string())?
                    .map(Some)
            } else {
                Ok(None)
            }
        })
    }
}
