mod client;
mod events;
mod native;

use client::{Client, Subscription};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use tokio::{sync::mpsc, time::Instant};
use tokio_util::sync::CancellationToken;
use wf_core::{
    AgentBackend, AgentEvent, AgentOutcome, AgentSpec, BackendCapabilities, BackendFuture,
    FailureKind, SandboxMode, TokenUsage,
};

use crate::CodexBackend;
pub use native::app_server_compatible;

#[derive(Debug)]
pub struct AppServerBackend {
    // Drop transport before removing the socket directory and its processes.
    client: Client,
    native: native::Processes,
    exec: CodexBackend,
}

impl AppServerBackend {
    /// Starts a version-checked server and one private WebSocket connection.
    ///
    /// # Errors
    /// Reports unsupported versions, startup failures or failed negotiation.
    pub async fn launch(exec: CodexBackend) -> Result<Self, String> {
        let (native, io) = native::Processes::launch(&exec).await?;
        let client = match Client::connect(io, CancellationToken::new()).await {
            Ok(client) => client,
            Err(error) => {
                let cleanup = native.shutdown().await;
                return Err(cleanup.err().map_or_else(
                    || error.clone(),
                    |cause| format!("{error}; cleanup failed: {cause}"),
                ));
            }
        };
        Ok(Self {
            client,
            native,
            exec,
        })
    }

    /// # Errors
    /// Reports a failure to reap the server or proxy.
    pub async fn shutdown(&self) -> Result<(), String> {
        self.client.shutdown().await;
        self.native.shutdown().await
    }
}

impl Drop for AppServerBackend {
    fn drop(&mut self) {
        self.client.close();
    }
}

impl AgentBackend for AppServerBackend {
    fn model_defaults(&self) -> Option<wf_core::ModelDefaults> {
        self.exec.model_defaults()
    }

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities {
            streaming: true,
            ..BackendCapabilities::default()
        }
    }

    fn run(
        &self,
        spec: AgentSpec,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
    ) -> BackendFuture<'_, AgentOutcome> {
        Box::pin(async move {
            let client = self.client.clone();
            self.exec
                .run_with(
                    spec,
                    events,
                    cancel,
                    move |cwd, spec, events, cancel| async move {
                        run_agent(&client, &cwd, spec, events, cancel).await
                    },
                )
                .await
                .unwrap_or_else(failure)
        })
    }
}

fn failure(reason: String) -> AgentOutcome {
    AgentOutcome::Failed {
        reason,
        kind: FailureKind::Generic,
        retryable: false,
    }
}

#[cfg(test)]
use tokio::io::{AsyncRead, AsyncWrite};

#[cfg(test)]
async fn run_stream(
    io: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    spec: AgentSpec,
    events: mpsc::Sender<AgentEvent>,
    cancel: CancellationToken,
) -> Result<AgentOutcome, String> {
    let client = Client::connect(io, CancellationToken::new()).await?;
    let result = run_agent(&client, Path::new("."), spec, events, cancel).await;
    client.close();
    result
}

async fn run_agent(
    client: &Client,
    cwd: &Path,
    spec: AgentSpec,
    events: mpsc::Sender<AgentEvent>,
    cancel: CancellationToken,
) -> Result<AgentOutcome, String> {
    if cancel.is_cancelled() {
        return Ok(AgentOutcome::Stopped);
    }
    let (sandbox, wire_sandbox) = match spec.sandbox {
        SandboxMode::ReadOnly => ("read-only", "readOnly"),
        SandboxMode::WorkspaceWrite => ("workspace-write", "workspaceWrite"),
    };
    let mut config = json!({
        "mcp_servers.codex-wf": {"command":"codex-wf","args":["mcp"],"enabled":false},
        "mcp_servers.codex-wf.enabled": false
    });
    if let Some(effort) = &spec.effort {
        config["model_reasoning_effort"] = json!(effort);
    }
    let opened = client
        .call(
            "thread/start",
            json!({
                "cwd":cwd,
                "sandbox":sandbox,
                "approvalPolicy":"never",
                "model":spec.model,
                "config":config,
                "developerInstructions":spec.resolved_type.as_ref().map(|role| &role.instructions),
                "ephemeral":true,
            }),
        )
        .await?;
    let id = opened["thread"]["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("app-server thread/start returned no thread ID")?;
    let result = if opened["sandbox"]["type"].as_str() == Some(wire_sandbox)
        || (spec.sandbox == SandboxMode::WorkspaceWrite && opened["sandbox"]["type"] == "readOnly")
    {
        let _ = events
            .send(AgentEvent::Started {
                session_id: Some(id.into()),
                effective_model: opened["model"].as_str().map(str::to_owned),
                effective_effort: opened["reasoningEffort"].as_str().map(str::to_owned),
            })
            .await;
        run_turn(client, id, spec, &events, &cancel).await
    } else {
        Err("app-server reported an invalid or broader sandbox".into())
    };
    let cleanup = client
        .call("thread/unsubscribe", json!({"threadId":id}))
        .await;
    cleanup.map_err(|error| format!("app-server thread cleanup failed: {error}"))?;
    result
}

struct Turn<'a> {
    client: &'a Client,
    thread: &'a str,
    id: &'a str,
    events: &'a mpsc::Sender<AgentEvent>,
    cancel: &'a CancellationToken,
}

async fn run_turn(
    client: &Client,
    thread: &str,
    spec: AgentSpec,
    events: &mpsc::Sender<AgentEvent>,
    cancel: &CancellationToken,
) -> Result<AgentOutcome, String> {
    if cancel.is_cancelled() {
        return Ok(AgentOutcome::Stopped);
    }
    let subscription = client.subscribe(thread)?;
    let response = client
        .call(
            "turn/start",
            json!({
                "threadId":thread,
                "input":[{"type":"text","text":spec.prompt,"text_elements":[]}],
                "outputSchema":spec.schema,
                "effort":spec.effort,
            }),
        )
        .await?;
    let id = response["turn"]["id"]
        .as_str()
        .ok_or("app-server turn/start returned no ID")?;
    Turn {
        client,
        thread,
        id,
        events,
        cancel,
    }
    .observe(subscription)
    .await
}

#[derive(Default)]
struct Observation {
    deltas: events::Deltas,
    text: Option<String>,
    usage: Option<TokenUsage>,
}

impl Turn<'_> {
    async fn observe(&self, mut subscription: Subscription) -> Result<AgentOutcome, String> {
        let mut observed = Observation::default();
        let result = self.receive(&mut subscription, &mut observed).await;
        observed.deltas.flush(self.events).await;
        if let Some(usage) = observed.usage {
            let _ = self.events.send(AgentEvent::Tokens { usage }).await;
        } else if matches!(result, Ok(AgentOutcome::Completed { .. })) {
            let _ = self.events.send(AgentEvent::Diagnostic {
                message: "Codex completed without token usage; budget cannot be measured for this agent".into(),
            }).await;
        }
        result
    }

    async fn receive(
        &self,
        subscription: &mut Subscription,
        observed: &mut Observation,
    ) -> Result<AgentOutcome, String> {
        let mut grace = None;
        loop {
            let frame = tokio::select! {
                biased;
                () = self.cancel.cancelled(), if grace.is_none() => {
                    let interrupted = tokio::time::timeout(
                        Duration::from_secs(2),
                        self.client.call("turn/interrupt", json!({"threadId":self.thread,"turnId":self.id})),
                    ).await;
                    if !matches!(interrupted, Ok(Ok(_))) {
                        let _ = self.events.send(AgentEvent::Diagnostic {
                            message: "app-server did not acknowledge turn interrupt within the deadline".into(),
                        }).await;
                    }
                    grace = Some(Instant::now() + Duration::from_secs(2));
                    continue;
                }
                () = wait_until(grace) => return Ok(AgentOutcome::Stopped),
                () = wait_until(observed.deltas.deadline()) => {
                    observed.deltas.flush(self.events).await;
                    continue;
                }
                frame = subscription.messages.recv() => frame.ok_or("app-server thread stream closed or overloaded")?,
            };
            let params = &frame["params"];
            let turn = &params["turn"];
            let id = params["turnId"].as_str().or_else(|| turn["id"].as_str());
            if id != Some(self.id) {
                continue;
            }
            match frame["method"].as_str().unwrap_or_default() {
                "turn/completed" if grace.is_some() => return Ok(AgentOutcome::Stopped),
                "turn/completed" => return completed(turn, observed.text.take()),
                "item/completed" if params["item"]["type"] == "agentMessage" => {
                    observed.text = params["item"]["text"].as_str().map(str::to_owned);
                }
                method @ ("item/started" | "item/completed") => {
                    if let Some(event) = events::tool(method, &params["item"]) {
                        let _ = self.events.send(event).await;
                    }
                }
                "thread/tokenUsage/updated" => {
                    if let Some(usage) = events::usage(params) {
                        observed.usage = Some(usage);
                        let _ = self.events.send(AgentEvent::UsageUpdate { usage }).await;
                    }
                }
                method => observed.deltas.push(method, params, self.events).await,
            }
        }
    }
}

async fn wait_until(deadline: Option<Instant>) {
    if let Some(deadline) = deadline {
        tokio::time::sleep_until(deadline).await;
    } else {
        std::future::pending::<()>().await;
    }
}

fn completed(turn: &Value, text: Option<String>) -> Result<AgentOutcome, String> {
    match turn["status"].as_str() {
        Some("completed") => {
            let text = text.ok_or("app-server completed without a final message")?;
            let value = serde_json::from_str(&text).ok();
            Ok(AgentOutcome::Completed {
                text,
                value,
                worktree: None,
            })
        }
        Some("interrupted") => Ok(AgentOutcome::Stopped),
        Some("failed") => {
            let error = &turn["error"];
            let reason = error["message"]
                .as_str()
                .unwrap_or("app-server turn failed");
            let kind = match error["codexErrorInfo"].as_str() {
                Some("usageLimitExceeded" | "sessionBudgetExceeded") => FailureKind::QuotaExhausted,
                Some("rateLimitExceeded") => FailureKind::RateLimit {
                    retry_after_ms: None,
                },
                Some("sandboxError" | "tooManyDenials") => FailureKind::SandboxDenied,
                _ => crate::events::failure_kind(error, reason),
            };
            Ok(AgentOutcome::Failed {
                reason: reason.into(),
                kind,
                retryable: matches!(kind, FailureKind::RateLimit { .. }),
            })
        }
        _ => Err("app-server emitted an invalid terminal turn status".into()),
    }
}

#[cfg(test)]
mod tests;
