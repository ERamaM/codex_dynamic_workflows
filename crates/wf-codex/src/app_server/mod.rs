mod approvals;
mod client;
mod events;
mod native;
mod session;
pub mod simulation;
mod steer;
mod trace;

use client::{Client, Subscription};
use futures_util::{StreamExt, stream::FuturesUnordered};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc, time::Duration};
use tokio::{sync::mpsc, time::Instant};
use tokio_util::sync::CancellationToken;
use wf_core::{
    AgentBackend, AgentEvent, AgentOutcome, AgentSpec, AgentTurn, ApprovalHandler,
    BackendCapabilities, BackendFuture, FailureKind, SandboxMode, SteerRequest, TokenUsage,
};

use crate::CodexBackend;
pub use native::app_server_compatible;

pub struct AppServerBackend {
    // Drop transport before removing the socket directory and its processes.
    client: Client,
    native: native::Processes,
    exec: CodexBackend,
}

impl std::fmt::Debug for AppServerBackend {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AppServerBackend")
            .field("exec", &self.exec)
            .finish_non_exhaustive()
    }
}

impl AppServerBackend {
    /// Starts a version-checked server and one private WebSocket connection.
    ///
    /// # Errors
    /// Reports unsupported versions, startup failures or failed negotiation.
    pub async fn launch(
        exec: CodexBackend,
        approvals: Option<Arc<dyn ApprovalHandler>>,
    ) -> Result<Self, String> {
        let (native, io) = native::Processes::launch(&exec).await?;
        let mut client =
            match Client::connect_with_approvals(io, CancellationToken::new(), approvals).await {
                Ok(client) => client,
                Err(error) => {
                    let cleanup = native.shutdown().await;
                    return Err(cleanup.err().map_or_else(
                        || error.clone(),
                        |cause| format!("{error}; cleanup failed: {cause}"),
                    ));
                }
            };
        client.traces = Some(exec.run_dir.join("agents"));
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
            sessions: true,
            streaming: true,
            interactive_approvals: self.client.interactive(),
        }
    }

    fn start_session(
        &self,
        spec: AgentSpec,
        cancel: CancellationToken,
    ) -> BackendFuture<'_, Result<Box<dyn wf_core::AgentSession>, String>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err("agent session startup cancelled".into());
            }
            let (cwd, worktree) = self.exec.worktree_for(&spec).await?;
            let opened = tokio::select! {
                result = open_thread(&self.client, &cwd, &spec) => result,
                () = cancel.cancelled() => Err("agent session startup cancelled".into()),
            };
            let thread = match opened {
                Ok(thread) => thread,
                Err(error) => {
                    if let Some(tree) = worktree {
                        let _ = tokio::task::spawn_blocking(move || drop(tree)).await;
                    }
                    return Err(error);
                }
            };
            Ok(
                Box::new(session::Session::new(self.client.clone(), thread, worktree))
                    as Box<dyn wf_core::AgentSession>,
            )
        })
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

    fn supports_steer(&self) -> bool {
        true
    }

    fn run_controlled(
        &self,
        spec: AgentSpec,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
        steering: mpsc::Receiver<SteerRequest>,
    ) -> BackendFuture<'_, AgentOutcome> {
        Box::pin(async move {
            let client = self.client.clone();
            self.exec
                .run_with(
                    spec,
                    events,
                    cancel,
                    move |cwd, spec, events, cancel| async move {
                        run_agent_with_steering(&client, &cwd, spec, events, cancel, Some(steering))
                            .await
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

#[cfg(test)]
async fn run_stream_controlled(
    io: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    spec: AgentSpec,
    events: mpsc::Sender<AgentEvent>,
    cancel: CancellationToken,
    steering: mpsc::Receiver<SteerRequest>,
) -> Result<AgentOutcome, String> {
    let client = Client::connect(io, CancellationToken::new()).await?;
    let result = run_agent_with_steering(
        &client,
        Path::new("."),
        spec,
        events,
        cancel,
        Some(steering),
    )
    .await;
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
    run_agent_with_steering(client, cwd, spec, events, cancel, None).await
}

async fn run_agent_with_steering(
    client: &Client,
    cwd: &Path,
    spec: AgentSpec,
    events: mpsc::Sender<AgentEvent>,
    cancel: CancellationToken,
    mut steering: Option<mpsc::Receiver<SteerRequest>>,
) -> Result<AgentOutcome, String> {
    if cancel.is_cancelled() {
        steer::reject_pending(&mut steering);
        return Ok(AgentOutcome::Stopped);
    }
    let opened = {
        let open = open_thread(client, cwd, &spec);
        tokio::pin!(open);
        loop {
            tokio::select! {
                result = &mut open => break result,
                () = cancel.cancelled() => {
                    steer::reject_pending(&mut steering);
                    return Ok(AgentOutcome::Stopped);
                }
                Some(request) = steer::next_received(&mut steering) => steer::reject(request.reply),
            }
        }
    };
    let thread = match opened {
        Ok(thread) => thread,
        Err(error) => {
            steer::reject_pending(&mut steering);
            return Err(error);
        }
    };
    let _ = events.send(thread.started()).await;
    let input = AgentTurn {
        prompt: spec.prompt,
        schema: spec.schema,
        model: None,
        effort: None,
        agent_id: spec.agent_id,
    };
    let result = run_turn(
        client,
        &thread,
        input,
        &events,
        &cancel,
        &mut TokenUsage::default(),
        &mut steering,
    )
    .await;
    steer::reject_pending(&mut steering);
    if let Err(message) = unsubscribe(client, &thread.id).await {
        let _ = events.send(AgentEvent::Diagnostic { message }).await;
    }
    result
}

struct OpenThread {
    id: String,
    model: Option<String>,
    effort: Option<String>,
    requested_effort: Option<String>,
    requested_model: Option<String>,
}
impl OpenThread {
    fn started(&self) -> AgentEvent {
        AgentEvent::Started {
            session_id: Some(self.id.clone()),
            effective_model: self.model.clone(),
            effective_effort: self.effort.clone(),
        }
    }
}

async fn unsubscribe(client: &Client, id: &str) -> Result<(), String> {
    tokio::time::timeout(
        Duration::from_secs(2),
        client.call("thread/unsubscribe", json!({"threadId":id})),
    )
    .await
    .map_err(|_| "app-server thread cleanup timed out".to_string())?
    .map(|_| ())
    .map_err(|error| format!("app-server thread cleanup failed: {error}"))
}

fn valid_thread_sandbox(sandbox: &Value, mode: SandboxMode, cwd: &Path) -> bool {
    if !sandbox["networkAccess"].is_null() && sandbox["networkAccess"] != false {
        return false;
    }
    match sandbox["type"].as_str() {
        Some("readOnly") => true,
        Some("workspaceWrite") if mode == SandboxMode::WorkspaceWrite => {
            sandbox["writableRoots"].as_array().is_some_and(|roots| {
                roots.is_empty()
                    || cwd.canonicalize().is_ok_and(|cwd| {
                        roots.iter().all(|root| {
                            root.as_str()
                                .map(Path::new)
                                .filter(|path| path.is_absolute())
                                .and_then(|path| path.canonicalize().ok())
                                .is_some_and(|path| path.starts_with(&cwd))
                        })
                    })
            })
        }
        _ => false,
    }
}

async fn open_thread(client: &Client, cwd: &Path, spec: &AgentSpec) -> Result<OpenThread, String> {
    let sandbox = match spec.sandbox {
        SandboxMode::ReadOnly => "read-only",
        SandboxMode::WorkspaceWrite => "workspace-write",
    };
    let mut config = json!({
        "mcp_servers.codex-wf": {"command":"codex-wf","args":["mcp"],"enabled":false},
        "mcp_servers.codex-wf.enabled": false
    });
    if let Some(effort) = &spec.effort {
        config["model_reasoning_effort"] = json!(effort);
    }
    let policy = approvals::policy(client.interactive());
    let opened = client
        .call(
            "thread/start",
            json!({
                "cwd":cwd,
                "sandbox":sandbox,
                "approvalPolicy":policy,
                "approvalsReviewer":"user",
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
    let rejection = if !valid_thread_sandbox(&opened["sandbox"], spec.sandbox, cwd) {
        Some("app-server reported an invalid or broader sandbox")
    } else if !approvals::same_policy(&opened["approvalPolicy"], &policy)
        || (client.interactive() && opened["approvalsReviewer"] != "user")
    {
        Some("app-server changed the required approval policy or reviewer")
    } else {
        None
    };
    if let Some(reason) = rejection {
        if let Err(cleanup) = unsubscribe(client, id).await {
            eprintln!("{cleanup}");
        }
        return Err(reason.into());
    }
    Ok(OpenThread {
        id: id.into(),
        model: opened["model"].as_str().map(str::to_owned),
        effort: opened["reasoningEffort"].as_str().map(str::to_owned),
        requested_effort: spec.effort.clone(),
        requested_model: spec.model.clone(),
    })
}

struct Turn<'a> {
    client: &'a Client,
    thread: &'a str,
    id: &'a str,
    agent: Option<&'a str>,
    events: &'a mpsc::Sender<AgentEvent>,
    cancel: &'a CancellationToken,
    steering: tokio::sync::Mutex<Option<mpsc::Receiver<SteerRequest>>>,
}

async fn run_turn(
    client: &Client,
    thread: &OpenThread,
    input: AgentTurn,
    events: &mpsc::Sender<AgentEvent>,
    cancel: &CancellationToken,
    baseline: &mut TokenUsage,
    steering: &mut Option<mpsc::Receiver<SteerRequest>>,
) -> Result<AgentOutcome, String> {
    if cancel.is_cancelled() {
        return Ok(AgentOutcome::Stopped);
    }
    let trace = match (client.traces.as_deref(), input.agent_id.as_deref()) {
        (Some(directory), Some(agent)) => Some(trace::Trace::open(directory, agent).await?),
        _ => None,
    };
    let subscription = client.subscribe(&thread.id)?;
    let start = client.call(
        "turn/start",
        json!({
            "threadId":thread.id,
            "input":[{"type":"text","text":input.prompt,"text_elements":[]}],
            "outputSchema":input.schema,
            "model":input.model,
            "effort":input.effort,
        }),
    );
    tokio::pin!(start);
    let response = loop {
        tokio::select! {
            biased;
            result = &mut start => break result?,
            () = cancel.cancelled() => {
                // A reply already on its way lets the observer interrupt by turn ID.
                let Ok(result) = tokio::time::timeout(Duration::from_millis(150), &mut start).await else {
                    return Ok(AgentOutcome::Stopped);
                };
                break result?;
            }
            Some(request) = steer::next_received(steering) => steer::reject(request.reply),
        }
    };
    let id = response["turn"]["id"]
        .as_str()
        .ok_or("app-server turn/start returned no ID")?;
    let turn = Turn {
        client,
        thread: &thread.id,
        id,
        agent: input.agent_id.as_deref(),
        events,
        cancel,
        steering: tokio::sync::Mutex::new(steering.take()),
    };
    let result = turn.observe(subscription, baseline, trace).await;
    let mut remaining = turn.steering.into_inner();
    steer::reject_pending(&mut remaining);
    result
}

#[derive(Default)]
struct Observation {
    deltas: events::Deltas,
    text: Option<String>,
    usage: Option<TokenUsage>,
    baseline: TokenUsage,
}

type ReviewQueue<'a> = FuturesUnordered<BackendFuture<'a, Result<(), String>>>;

impl Turn<'_> {
    async fn observe(
        &self,
        mut subscription: Subscription,
        baseline: &mut TokenUsage,
        mut trace: Option<trace::Trace>,
    ) -> Result<AgentOutcome, String> {
        let mut observed = Observation {
            baseline: *baseline,
            ..Observation::default()
        };
        let result = self
            .receive(&mut subscription, &mut observed, &mut trace)
            .await;
        observed.deltas.flush(self.events).await;
        if let Some(total) = observed.usage {
            let usage = total.since(*baseline);
            *baseline = total;
            let _ = self.events.send(AgentEvent::Tokens { usage }).await;
        } else if matches!(result, Ok(AgentOutcome::Completed { .. })) {
            let _ = self.events.send(AgentEvent::Diagnostic {
                message: "Codex completed without token usage; budget cannot be measured for this agent".into(),
            }).await;
        }
        if let Some(trace) = trace {
            trace.finish().await?;
        }
        result
    }

    async fn receive(
        &self,
        subscription: &mut Subscription,
        observed: &mut Observation,
        trace: &mut Option<trace::Trace>,
    ) -> Result<AgentOutcome, String> {
        let review_cancel = self.cancel.child_token();
        let mut reviews = ReviewQueue::new();
        let result = self
            .receive_frames(subscription, observed, trace, &review_cancel, &mut reviews)
            .await;
        if !reviews.is_empty() {
            review_cancel.cancel();
            let _ = tokio::time::timeout(Duration::from_millis(400), async {
                while reviews.next().await.is_some() {}
            })
            .await;
            let _ = self
                .events
                .send(AgentEvent::ApprovalWait { pending: false })
                .await;
        }
        result
    }

    async fn receive_frames<'a>(
        &'a self,
        subscription: &mut Subscription,
        observed: &mut Observation,
        trace: &mut Option<trace::Trace>,
        review_cancel: &'a CancellationToken,
        reviews: &mut ReviewQueue<'a>,
    ) -> Result<AgentOutcome, String> {
        let mut grace = None;
        let mut pending_steer: Option<steer::PendingSteer<'a>> = None;
        loop {
            let accepting = pending_steer.is_none() && grace.is_none();
            let (frame_sequence, frame) = tokio::select! {
                biased;
                () = self.cancel.cancelled(), if grace.is_none() => {
                    if let Some(pending) = pending_steer.take() {
                        pending.uncertain();
                    }
                    let interrupted = tokio::time::timeout(
                        Duration::from_secs(2),
                        self.client.call("turn/interrupt", json!({"threadId":self.thread,"turnId":self.id})),
                    ).await;
                    if !matches!(interrupted, Ok(Ok(_))) {
                        let _ = self.events.send(AgentEvent::Diagnostic {
                            message: "app-server did not acknowledge turn interrupt within the deadline".into(),
                        }).await;
                    }
                    grace = Some(Instant::now() + Duration::from_secs(1));
                    continue;
                }
                () = wait_until(grace) => {
                    if let Some(pending) = pending_steer.take() {
                        pending.uncertain();
                    }
                    return Ok(AgentOutcome::Stopped);
                }
                () = wait_until(observed.deltas.deadline()) => {
                    observed.deltas.flush(self.events).await;
                    continue;
                }
                Some(result) = reviews.next(), if !reviews.is_empty() => {
                    if reviews.is_empty() {
                        let _ = self.events.send(AgentEvent::ApprovalWait { pending: false }).await;
                    }
                    result?;
                    continue;
                }
                frame = subscription.next_ordered() => frame.ok_or("app-server thread stream closed or overloaded")?,
                Some(request) = steer::next_turn_request(&self.steering), if accepting => {
                    self.queue_steer(request, &mut pending_steer);
                    continue;
                }
                result = steer::pending_result(&mut pending_steer) => {
                    if let Some(pending) = pending_steer.take() {
                        pending.complete(result);
                    }
                    continue;
                }
            };
            let dropped = subscription.take_dropped_deltas();
            if dropped != 0 {
                let _ = self.events.send(AgentEvent::Diagnostic {
                    message: format!("app-server skipped {dropped} display deltas to preserve control delivery"),
                }).await;
            }
            let action = self
                .handle_frame(frame, observed, trace, review_cancel, reviews, grace)
                .await?;
            if let Some(outcome) = action {
                if let Some(pending) = pending_steer.take() {
                    pending.complete_before_terminal(frame_sequence);
                }
                return Ok(outcome);
            }
        }
    }

    fn queue_steer<'a>(
        &'a self,
        request: SteerRequest,
        pending: &mut Option<steer::PendingSteer<'a>>,
    ) {
        if pending.is_some()
            || self.cancel.is_cancelled()
            || !steer::message_valid(&request.message)
        {
            steer::reject(request.reply);
            return;
        }
        *pending = Some(steer::PendingSteer::start(
            self.client,
            self.thread,
            self.id,
            &request.message,
            request.reply,
        ));
    }

    async fn handle_frame<'a>(
        &'a self,
        frame: Value,
        observed: &mut Observation,
        trace: &mut Option<trace::Trace>,
        review_cancel: &'a CancellationToken,
        reviews: &mut ReviewQueue<'a>,
        grace: Option<Instant>,
    ) -> Result<Option<AgentOutcome>, String> {
        let params = &frame["params"];
        let turn = &params["turn"];
        let id = params["turnId"].as_str().or_else(|| turn["id"].as_str());
        if id == Some(self.id)
            && let Some(trace) = trace
        {
            trace.write(&frame).await?;
        }
        if frame.get("id").is_some() {
            if id == Some(self.id) && !self.cancel.is_cancelled() && reviews.len() < 16 {
                if reviews.is_empty() {
                    let _ = self
                        .events
                        .send(AgentEvent::ApprovalWait { pending: true })
                        .await;
                }
                reviews.push(Box::pin(approvals::review(
                    self.client,
                    frame,
                    self.agent,
                    self.events,
                    review_cancel,
                )));
            } else {
                self.client.respond(&frame, false).await?;
            }
            return Ok(None);
        }
        if id != Some(self.id) {
            return Ok(None);
        }
        match frame["method"].as_str().unwrap_or_default() {
            "turn/completed" if grace.is_some() => Ok(Some(AgentOutcome::Stopped)),
            "turn/completed" => completed(turn, observed.text.take()).map(Some),
            "item/completed" if params["item"]["type"] == "agentMessage" => {
                observed.text = params["item"]["text"].as_str().map(str::to_owned);
                Ok(None)
            }
            method @ ("item/started" | "item/completed") => {
                if let Some(event) = events::tool(method, &params["item"]) {
                    let _ = self.events.send(event).await;
                }
                Ok(None)
            }
            "thread/tokenUsage/updated" => {
                if let Some(usage) = events::usage(params) {
                    observed.usage = Some(usage);
                    let _ = self
                        .events
                        .send(AgentEvent::UsageUpdate {
                            usage: usage.since(observed.baseline),
                        })
                        .await;
                }
                Ok(None)
            }
            method => {
                observed.deltas.push(method, params, self.events).await;
                Ok(None)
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

fn upstream_error(error: &Value) -> Value {
    let info = &error["codexErrorInfo"];
    let tagged = info
        .as_object()
        .and_then(|fields| (fields.len() == 1).then(|| fields.iter().next()).flatten());
    let name = info
        .as_str()
        .or_else(|| tagged.map(|(name, _)| name.as_str()));
    let code = match name {
        Some("usageLimitExceeded") => Some("usage_limit_reached"),
        Some(
            "sessionBudgetExceeded"
            | "apiKeySpendLimitExceeded"
            | "projectSpendLimitExceeded"
            | "organizationSpendLimitExceeded",
        ) => Some("balance_exhausted"),
        Some("rateLimitExceeded") => Some("rate_limit_exceeded"),
        Some("sandboxError" | "tooManyDenials") => Some("sandbox_denied"),
        Some("serverOverloaded" | "internalServerError" | "flexUnavailable") => {
            Some("server_error")
        }
        Some("timeout" | "requestTimeout") => Some("timeout"),
        Some("unauthorized" | "authenticationError" | "invalidApiKey") => {
            Some("authentication_failed")
        }
        _ => None,
    };
    let mut normalized = error.as_object().cloned().unwrap_or_default();
    if let Some(code) = code {
        normalized.insert("code".into(), json!(code));
    }
    if let Some((_, details)) = tagged {
        for (target, source) in [
            ("status", "httpStatusCode"),
            ("retryAfterMs", "retryAfterMs"),
            ("retry_after_ms", "retry_after_ms"),
        ] {
            if let Some(value) = details.get(source).filter(|value| !value.is_null()) {
                normalized.entry(target).or_insert_with(|| value.clone());
            }
        }
        for key in [
            "resetUtcMs",
            "reset_utc_ms",
            "resetAtMs",
            "reset_at_ms",
            "resetsAtMs",
            "resets_at_ms",
            "resetAt",
            "reset_at",
            "resetsAt",
            "resets_at",
        ] {
            if let Some(value) = details.get(key).filter(|value| !value.is_null()) {
                normalized.entry(key).or_insert_with(|| value.clone());
            }
        }
    }
    Value::Object(normalized)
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
            let normalized = upstream_error(error);
            let kind = crate::events::failure_kind(&normalized, reason);
            Ok(AgentOutcome::Failed {
                reason: reason.into(),
                kind,
                retryable: crate::events::retryable(&normalized, reason, kind),
            })
        }
        _ => Err("app-server emitted an invalid terminal turn status".into()),
    }
}

#[cfg(test)]
mod tests;
