//! Process-independent concurrency, cancellation, retries, schema and token limits.
#[path = "scheduler_control.rs"]
mod agent_control;
#[path = "scheduler_session.rs"]
mod conversation;
#[path = "scheduler/routing.rs"]
mod routing;
#[path = "team_live.rs"]
mod team_live;
#[cfg(test)]
#[path = "team_live_tests.rs"]
mod team_live_tests;
mod warmup;
use crate::quota::{ArmedQuota, PauseReason, PauseState};
use crate::{
    AgentReport, AgentRequest, EngineHost, HostError, ReuseDecision, ReusePolicy,
    adaptive::{AdaptiveLimiter, Permit},
};
use agent_control::AttemptLease;
pub use agent_control::SteerOutcome;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AgentDirective {
    None,
    Stop,
    Restart,
}
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fmt,
    future::Future,
    hash::{DefaultHasher, Hash, Hasher},
    pin::Pin,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;
use wf_core::{
    AgentBackend, AgentEvent, AgentKey, AgentOutcome, AgentSession, AgentSpec, FailureKind, Limits,
    RunEvent, agent_key_with_context,
};

pub use wf_core::EventSink;

#[derive(Debug, Default)]
struct State {
    count: usize,
    next_id: usize,
    occurrences: BTreeMap<AgentKey, u32>,
    session_occurrences: BTreeMap<AgentKey, u32>,
    phase: Option<String>,
}

pub struct Scheduler {
    backend: Arc<dyn AgentBackend>,
    defaults: Option<wf_core::ModelDefaults>,
    configured_defaults: wf_core::config::AgentDefaults,
    agent_types: Option<Arc<dyn wf_core::AgentTypeRegistry>>,
    ceiling: wf_core::SandboxMode,
    workflows: Option<Arc<dyn crate::WorkflowSource>>,
    limits: Limits,
    budget: Option<u64>,
    usage: Mutex<crate::reuse::UsageTotals>,
    budget_mode: wf_core::config::BudgetMode,
    permits: Arc<AdaptiveLimiter>,
    paused: watch::Sender<bool>,
    cancel: CancellationToken,
    state: Mutex<State>,
    events: Mutex<Vec<RunEvent>>,
    sink: Option<Arc<dyn EventSink>>,
    failure: Mutex<Option<String>>,
    pause_changes: Mutex<PauseState>,
    pause_epoch: watch::Sender<u64>,
    quota_epoch_ms: u64,
    reuse: Mutex<Option<ReusePolicy>>,
    repo: tokio::sync::Mutex<crate::repo::RepoReads>,
    team: tokio::sync::Mutex<crate::team::TeamBoard>,
    team_ops: tokio::sync::Mutex<()>,
    team_plan: Mutex<Option<Value>>,
    team_clock: tokio::time::Instant,
    team_live: Mutex<team_live::LiveState>,
    repo_provider: Option<Arc<dyn crate::RepoProvider>>,
    repository_state: Option<String>,
    rerun_override: Option<(AgentKey, wf_core::ModelDefaults)>,
    worktrees: Mutex<BTreeMap<std::path::PathBuf, wf_core::WorktreeInfo>>,
    controls: Mutex<BTreeMap<String, agent_control::AgentControl>>,
    audits: Mutex<Vec<wf_core::ControlAudit>>,
    cache_warmup: bool,
    warmups: Arc<warmup::WarmupGroups>,
    routing_policy: Option<wf_core::config::RoutingPolicy>,
    quota_wake: Option<Arc<dyn crate::QuotaWake>>,
}

enum Attempt {
    Outcome(AgentOutcome),
    Restart,
}

enum PermitWait {
    Acquired(Permit),
    Outcome(AgentOutcome),
    Restart,
}

enum RetryWait {
    Retry(String),
    Stop,
    Timeout,
}

enum FinishAction {
    Complete(AgentOutcome),
    Stop,
    Restart,
}

const RESTART_REASON: &str = "restart requested by user";

fn event_activity(event: &AgentEvent) -> &'static str {
    match event {
        AgentEvent::Started { .. } => "started",
        AgentEvent::ToolCall { .. } => "tool_call",
        AgentEvent::Activity { .. } | AgentEvent::ActivityDelta { .. } => "activity",
        AgentEvent::UsageUpdate { .. } => "usage_update",
        AgentEvent::Tokens { .. } => "tokens",
        AgentEvent::Diagnostic { .. } => "diagnostic",
        AgentEvent::Heartbeat => "heartbeat",
        AgentEvent::Configured { .. } => "configured",
        AgentEvent::ApprovalWait { .. } => "approval_wait",
    }
}

struct AgentExecution {
    scope: CancellationToken,
    deadline: Option<tokio::time::Instant>,
    tokens: Option<u64>,
    first_permit: Option<Permit>,
    quota_safe: bool,
    warmup: Option<warmup::WarmupGuard>,
}

struct Dispatch<'a> {
    session: &'a mut Option<Box<dyn AgentSession>>,
    enabled: bool,
    restore: Result<Option<String>, String>,
}

impl Dispatch<'_> {
    async fn run_controlled(
        &mut self,
        backend: &dyn AgentBackend,
        mut spec: AgentSpec,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
        steering: Option<mpsc::Receiver<wf_core::SteerRequest>>,
    ) -> AgentOutcome {
        if !self.enabled {
            return match steering {
                Some(steering) => backend.run_controlled(spec, events, cancel, steering).await,
                None => backend.run(spec, events, cancel).await,
            };
        }
        drop(steering);
        if self.session.is_none() {
            let context = match std::mem::replace(&mut self.restore, Ok(None)) {
                Ok(context) => context,
                Err(reason) => {
                    return AgentOutcome::Failed {
                        reason,
                        kind: FailureKind::Generic,
                        retryable: false,
                    };
                }
            };
            match backend.start_session(spec.clone(), cancel.clone()).await {
                Ok(session) => *self.session = Some(session),
                Err(_) if cancel.is_cancelled() => return AgentOutcome::Stopped,
                Err(reason) => {
                    return AgentOutcome::Failed {
                        reason,
                        kind: FailureKind::Generic,
                        retryable: false,
                    };
                }
            }
            if let Some(context) = context {
                spec.prompt = format!("{context}\n\nNext user message:\n{}", spec.prompt);
            }
        }
        match self.session.as_ref() {
            Some(session) => {
                session
                    .send(
                        wf_core::AgentTurn {
                            prompt: spec.prompt,
                            schema: spec.schema,
                            model: spec.model,
                            effort: spec.effort,
                            agent_id: spec.agent_id,
                        },
                        events,
                        cancel,
                    )
                    .await
            }
            None => AgentOutcome::Stopped,
        }
    }
}

struct ConversationTurn<'a> {
    key: &'a str,
    session: &'a mut Option<Box<dyn AgentSession>>,
    reusable: bool,
    restore: Result<Option<String>, String>,
}

impl AgentExecution {
    fn release_warmup(&mut self) {
        self.warmup = None;
    }

    async fn deadline(deadline: Option<tokio::time::Instant>) {
        if let Some(deadline) = deadline {
            tokio::time::sleep_until(deadline).await;
        } else {
            std::future::pending::<()>().await;
        }
    }

    fn timeout() -> AgentOutcome {
        AgentOutcome::Failed {
            reason: "agent wall timeout".into(),
            kind: FailureKind::Timeout,
            retryable: false,
        }
    }
}
#[derive(Default)]
struct RetryCounts {
    generic: u32,
    rate_limit: usize,
    schema: u32,
}

enum AttemptResult {
    Finish(AgentOutcome),
    Retry {
        reason: String,
        delay: Duration,
    },
    Quota {
        outcome: AgentOutcome,
        reset_utc_ms: u64,
    },
}

enum AttemptFlow {
    Complete(AgentOutcome),
    Stop,
    Restart,
    Retry(String),
    Timeout,
}

enum QuotaOutcome {
    Retry(String),
    Finish(AgentOutcome),
    Stop,
    Restart,
    Timeout,
}

enum QuotaArm {
    Armed,
    Manual,
    NotArmed,
}

enum QuotaWaitState {
    Armed,
    Manual,
    Resumed,
    Cancelled,
}

struct QuotaFailure {
    outcome: AgentOutcome,
    reset_utc_ms: u64,
}

const MAX_QUOTA_RESET_MS: u64 = 24 * 60 * 60 * 1000;
const QUOTA_POLL_INTERVAL: Duration = Duration::from_millis(100);
const RATE_LIMIT_DELAYS: [u64; 5] = [2000, 4000, 8000, 16000, 30000];

fn utc_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

fn rate_delay(id: &str, index: usize, retry_after_ms: Option<u64>) -> Duration {
    if let Some(ms) = retry_after_ms {
        return Duration::from_millis(ms.clamp(1, 120_000));
    }
    let mut hash = DefaultHasher::new();
    (id, index).hash(&mut hash);
    let percentage = 80 + hash.finish() % 41;
    Duration::from_millis((RATE_LIMIT_DELAYS[index] * percentage / 100).min(30_000))
}

enum Reservation {
    Stopped,
    Reused {
        id: String,
        key: AgentKey,
        outcome: AgentOutcome,
    },
    Started {
        id: String,
        key: AgentKey,
    },
}
impl fmt::Debug for Scheduler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scheduler")
            .field("limits", &self.limits)
            .field("budget", &self.budget)
            .field("spent", &self.spent())
            .field("cache_warmup", &self.cache_warmup)
            .field("routing_policy_configured", &self.routing_policy.is_some())
            .field("quota_wake_configured", &self.quota_wake.is_some())
            .finish_non_exhaustive()
    }
}

fn validate_output(
    validator: &jsonschema::JSONSchema,
    text: &str,
    value: Option<Value>,
) -> Result<Value, String> {
    let value = value.map_or_else(
        || serde_json::from_str(text).map_err(|error| error.to_string()),
        Ok,
    )?;
    if let Err(mut errors) = validator.validate(&value) {
        return Err(errors
            .next()
            .map_or_else(|| "validation failed".into(), |error| error.to_string()));
    }
    Ok(value)
}

impl Scheduler {
    #[must_use]
    pub fn with_budget_mode(mut self, mode: wf_core::config::BudgetMode) -> Self {
        self.budget_mode = mode;
        self
    }

    #[must_use]
    pub fn with_cache_warmup(mut self, enabled: bool) -> Self {
        self.cache_warmup = enabled;
        self
    }

    #[must_use]
    pub fn with_routing_policy(mut self, policy: Option<wf_core::config::RoutingPolicy>) -> Self {
        self.routing_policy = policy;
        self
    }

    #[must_use]
    pub fn with_quota_wake(mut self, wake: Arc<dyn crate::QuotaWake>) -> Self {
        self.quota_wake = Some(wake);
        self
    }

    fn usage_totals(&self) -> crate::reuse::UsageTotals {
        *self
            .usage
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn account_usage(&self, usage: wf_core::TokenUsage) -> Result<(), String> {
        let mut totals = self
            .usage
            .lock()
            .map_err(|_| "token accounting lock poisoned")?;
        let previous = totals.total(self.budget_mode);
        totals.observed.accumulate(usage);
        let current = totals.total(self.budget_mode);
        drop(totals);
        if self
            .budget
            .is_some_and(|limit| previous < limit && current >= limit)
        {
            self.record(RunEvent::Limit {
                message:
                    "token budget reached; no new agents will start, active agents can overshoot"
                        .into(),
            })?;
        }
        Ok(())
    }

    #[must_use]
    pub fn with_repository_state(mut self, state: String) -> Self {
        self.repository_state = Some(state);
        self
    }

    #[must_use]
    pub fn with_repo_provider(mut self, provider: Arc<dyn crate::RepoProvider>) -> Self {
        self.repo_provider = Some(provider);
        self
    }

    #[must_use]
    pub fn with_invalidated_repo(mut self) -> Self {
        self.repo.get_mut().invalidate();
        self
    }

    #[must_use]
    pub fn with_workflows(mut self, source: Arc<dyn crate::WorkflowSource>) -> Self {
        self.workflows = Some(source);
        self
    }
    #[must_use]
    pub fn with_agent_types(
        mut self,
        registry: Arc<dyn wf_core::AgentTypeRegistry>,
        ceiling: wf_core::SandboxMode,
    ) -> Self {
        self.agent_types = Some(registry);
        self.ceiling = ceiling;
        self
    }
    #[must_use]
    pub fn with_configured_defaults(mut self, defaults: wf_core::config::AgentDefaults) -> Self {
        self.configured_defaults = defaults;
        self
    }
    /// Compatibility entry point for direct process-independent callers.
    pub fn start_agent(
        &self,
        request: impl Into<AgentRequest>,
    ) -> Pin<Box<dyn Future<Output = Result<Value, String>> + Send + '_>> {
        <Self as EngineHost>::start_agent(self, request.into())
    }
    fn resolve_agent(&self, request: AgentRequest) -> Result<AgentSpec, String> {
        let def = request
            .spec
            .agent_type
            .as_ref()
            .map(|name| {
                self.agent_types
                    .as_ref()
                    .ok_or("agent type registry unavailable")?
                    .resolve(name)
            })
            .transpose()?;
        self.apply_agent_defaults(request, def)
    }

    async fn resolve_request(&self, request: AgentRequest) -> Result<AgentSpec, String> {
        let def = if let Some(name) = request.spec.agent_type.clone() {
            let registry = self
                .agent_types
                .clone()
                .ok_or("agent type registry unavailable")?;
            Some(
                tokio::task::spawn_blocking(move || registry.resolve(&name))
                    .await
                    .map_err(|e| e.to_string())??,
            )
        } else {
            None
        };
        self.apply_agent_defaults(request, def)
    }

    fn apply_agent_defaults(
        &self,
        request: AgentRequest,
        def: Option<wf_core::AgentTypeDef>,
    ) -> Result<AgentSpec, String> {
        let mut spec = request.spec;
        let role = def
            .as_ref()
            .map(|def| def.name.clone())
            .or_else(|| spec.agent_type.clone());
        if let Some(def) = def {
            if !request.sandbox_explicit {
                spec.sandbox = def.sandbox.unwrap_or_default();
            }
            if def.sandbox == Some(wf_core::SandboxMode::ReadOnly)
                && (spec.sandbox == wf_core::SandboxMode::WorkspaceWrite
                    || spec.isolation.is_some())
            {
                return Err("agent exceeds agent type sandbox".into());
            }
            if spec.model.is_none() {
                spec.model = def.model;
            }
            if spec.effort.is_none() {
                spec.effort = def.effort;
            }
            spec.resolved_type = Some(wf_core::ResolvedAgentType {
                name: def.name,
                digest: def.digest,
                source: def.source,
                instructions: def.instructions,
            });
        }
        if self.ceiling == wf_core::SandboxMode::ReadOnly
            && (spec.sandbox == wf_core::SandboxMode::WorkspaceWrite || spec.isolation.is_some())
        {
            return Err("agent type exceeds approved meta.sandbox".into());
        }
        routing::apply(self.routing_policy.as_ref(), &mut spec, role.as_deref())?;
        if spec.model.is_none() {
            spec.model.clone_from(&self.configured_defaults.model);
        }
        if spec.effort.is_none() {
            spec.effort.clone_from(&self.configured_defaults.effort);
        }
        Ok(spec)
    }
    /// # Errors
    /// Rejects limits outside the fixed security bounds.
    pub fn new(
        backend: Arc<dyn AgentBackend>,
        limits: Limits,
        budget: Option<u64>,
    ) -> Result<Self, String> {
        if !(1..=16).contains(&limits.max_concurrent)
            || limits.max_agents > 1000
            || limits.max_items > 4096
        {
            return Err("invalid limits: concurrency 1..16, agents <=1000, items <=4096".into());
        }
        let (paused, _) = watch::channel(false);
        let (pause_epoch, _) = watch::channel(0_u64);
        Ok(Self {
            defaults: backend.model_defaults(),
            configured_defaults: wf_core::config::AgentDefaults::default(),
            agent_types: None,
            ceiling: wf_core::SandboxMode::WorkspaceWrite,
            workflows: None,
            backend,
            permits: AdaptiveLimiter::new(limits.max_concurrent),
            limits,
            budget,
            usage: Mutex::default(),
            budget_mode: wf_core::config::BudgetMode::default(),
            paused,
            cancel: CancellationToken::new(),
            state: Mutex::new(State::default()),
            events: Mutex::new(vec![]),
            sink: None,
            failure: Mutex::new(None),
            pause_changes: Mutex::new(PauseState::default()),
            pause_epoch,
            quota_epoch_ms: utc_now_ms(),
            reuse: Mutex::new(None),
            repo: tokio::sync::Mutex::default(),
            team: tokio::sync::Mutex::new(crate::team::TeamBoard::default()),
            team_ops: tokio::sync::Mutex::new(()),
            team_plan: Mutex::new(None),
            team_clock: tokio::time::Instant::now(),
            team_live: Mutex::new(team_live::LiveState::default()),
            repo_provider: None,
            repository_state: None,
            rerun_override: None,
            worktrees: Mutex::new(BTreeMap::new()),
            controls: Mutex::new(BTreeMap::new()),
            audits: Mutex::new(Vec::new()),
            cache_warmup: false,
            warmups: Arc::new(warmup::WarmupGroups::new()),
            routing_policy: None,
            quota_wake: None,
        })
    }

    #[must_use]
    pub fn with_sink(mut self, sink: Arc<dyn EventSink>) -> Self {
        self.sink = Some(sink);
        self
    }

    /// # Errors
    /// Reports poisoned scheduler state; callers must configure reuse before running.
    pub fn with_reuse(mut self, mut policy: ReusePolicy) -> Result<Self, String> {
        let team = policy.take_team()?;
        *self.repo.get_mut() = std::mem::take(&mut policy.repo);
        *self
            .usage
            .get_mut()
            .map_err(|_| "token accounting lock poisoned")? = policy.usage;
        self.state
            .lock()
            .map_err(|_| "scheduler lock poisoned")?
            .next_id = policy.next_agent_id();
        if let Some((board, plan)) = team {
            *self.team.get_mut() = board;
            *self
                .team_plan
                .get_mut()
                .map_err(|_| "team plan lock poisoned")? = Some(plan);
        }
        *self.reuse.lock().map_err(|_| "reuse lock poisoned")? = Some(policy);
        Ok(self)
    }

    /// # Errors
    /// Rejects an unknown prior agent or invalid model overrides.
    pub fn with_rerun_override(
        mut self,
        agent_id: &str,
        overrides: wf_core::ModelDefaults,
    ) -> Result<Self, String> {
        overrides.validate()?;
        let policy = self.reuse.get_mut().map_err(|_| "reuse lock poisoned")?;
        let key = policy
            .as_ref()
            .and_then(|policy| policy.start_key(agent_id))
            .ok_or_else(|| format!("resume agent not found: {agent_id}"))?;
        self.rerun_override = Some((key.clone(), overrides));
        Ok(self)
    }

    pub fn pause(&self) {
        self.set_pause(true, PauseReason::Manual);
    }
    pub fn continue_run(&self) {
        self.set_pause(false, PauseReason::Running);
    }
    fn set_pause(&self, paused: bool, reason: PauseReason) {
        let Ok(mut state) = self.pause_changes.lock() else {
            self.fail("pause lock poisoned".into());
            return;
        };
        if paused && reason == PauseReason::Quota && state.reason == PauseReason::Manual {
            return;
        }
        state.reason = if paused { reason } else { PauseReason::Running };
        if !paused || reason == PauseReason::Manual {
            state.armed = None;
            if let Some(wake) = &self.quota_wake {
                wake.cancel();
            }
        }
        if self.record(RunEvent::Paused { paused }).is_ok() {
            self.paused.send_replace(paused);
            self.pause_epoch
                .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
        }
    }
    #[must_use]
    pub fn is_paused(&self) -> bool {
        *self.paused.borrow()
    }
    pub fn stop(&self) {
        if let Ok(mut state) = self.pause_changes.lock() {
            state.armed = None;
            if let Some(wake) = &self.quota_wake {
                wake.cancel();
            }
            self.cancel.cancel();
        } else {
            if let Some(wake) = &self.quota_wake {
                wake.cancel();
            }
            self.cancel.cancel();
        }
    }
    #[must_use]
    pub fn cancellation(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// # Errors
    /// Returns an error if an earlier panic poisoned the event buffer.
    pub fn events(&self) -> Result<Vec<RunEvent>, String> {
        self.events
            .lock()
            .map(|v| v.clone())
            .map_err(|_| "event lock poisoned".into())
    }

    fn record(&self, event: RunEvent) -> Result<(), String> {
        self.record_inner(event)
            .inspect_err(|message| self.fail(message.clone()))
    }

    async fn persist_event(&self, event: RunEvent) -> Result<(), String> {
        let result = if let Some(sink) = &self.sink {
            sink.emit_async(event).await
        } else {
            self.record_inner(event)
        };
        result.inspect_err(|message| self.fail(message.clone()))
    }

    fn record_inner(&self, event: RunEvent) -> Result<(), String> {
        if let Some(sink) = &self.sink {
            return sink.emit(&event);
        }
        let mut events = self.events.lock().map_err(|_| "event lock poisoned")?;
        if events.len() >= 100_000 {
            return Err("in-memory event buffer limit reached; configure a durable sink".into());
        }
        events.push(event);
        Ok(())
    }

    fn fail(&self, message: String) {
        if let Ok(mut failure) = self.failure.lock() {
            failure.get_or_insert(message);
        }
        self.cancel.cancel();
    }

    async fn unpaused(&self) -> bool {
        let mut paused = self.paused.subscribe();
        loop {
            if self.cancel.is_cancelled() {
                return false;
            }
            if !*paused.borrow_and_update() {
                return true;
            }
            tokio::select! {()=self.cancel.cancelled()=>return false,result=paused.changed()=>if result.is_err(){return false;}}
        }
    }

    async fn observe(
        &self,
        id: &str,
        event: AgentEvent,
        tokens: &mut Option<u64>,
    ) -> Result<(), String> {
        if let AgentEvent::Tokens { usage } = &event {
            *tokens = Some(
                tokens
                    .unwrap_or_default()
                    .saturating_add(usage.gross_total()),
            );
            self.account_usage(*usage)?;
        }
        self.update_activity(id, event_activity(&event));
        self.persist_event(RunEvent::AgentUpdate {
            id: id.into(),
            event,
        })
        .await
    }

    async fn attempt(
        &self,
        id: &str,
        generation: u32,
        spec: AgentSpec,
        directive: &mut watch::Receiver<AgentDirective>,
        execution: &mut AgentExecution,
        dispatch: &mut Dispatch<'_>,
    ) -> Result<Attempt, String> {
        match *directive.borrow_and_update() {
            AgentDirective::Stop => return Ok(Attempt::Outcome(AgentOutcome::Stopped)),
            AgentDirective::Restart => return Ok(Attempt::Restart),
            AgentDirective::None => {}
        }
        let stall =
            Duration::from_millis(spec.stall_ms.unwrap_or(self.limits.default_agent_stall_ms));
        let cancel = self.cancel.child_token();
        let _guard = cancel.clone().drop_guard();
        let (tx, mut rx) = mpsc::channel(64);
        let (can_steer, reason, unsupported) = self.attempt_steering(dispatch.enabled);
        let (steering_tx, steering_rx) = if can_steer {
            let (tx, rx) = mpsc::channel(16);
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        self.mark_attempt_active(id, generation, steering_tx, can_steer, reason, unsupported)?;
        let _attempt_lease = AttemptLease::new(self, id, generation);
        let future =
            dispatch.run_controlled(self.backend.as_ref(), spec, tx, cancel.clone(), steering_rx);
        tokio::pin!(future);
        let timeout = tokio::time::sleep(stall);
        tokio::pin!(timeout);
        let mut receiving = true;
        let mut approval_pending = false;
        let interrupted = loop {
            tokio::select! {
                biased;
                ()=AgentExecution::deadline(execution.deadline)=>break Ok(Attempt::Outcome(AgentExecution::timeout())),
                ()=execution.scope.cancelled()=>break Ok(Attempt::Outcome(AgentOutcome::Stopped)),
                ()=self.cancel.cancelled()=>break Ok(Attempt::Outcome(AgentOutcome::Stopped)),
                changed=directive.changed()=>{
                    if changed.is_err() { break Err("agent control closed".into()); }
                    match *directive.borrow_and_update() {
                        AgentDirective::Stop=>break Ok(Attempt::Outcome(AgentOutcome::Stopped)),
                        AgentDirective::Restart=>break Ok(Attempt::Restart),
                        AgentDirective::None=>{},
                    }
                },
                event=rx.recv(),if receiving=>match event {
                    Some(event)=>{
                        if warmup::is_response_event(&event) {
                            execution.release_warmup();
                        }
                        if let AgentEvent::ApprovalWait { pending } = &event {
                            approval_pending = *pending;
                        }
                        if let Err(error) = self.observe(id,event,&mut execution.tokens).await { break Err(error); }
                        let Some(deadline) = tokio::time::Instant::now().checked_add(stall) else { break Err("stall deadline exceeds the clock range".into()); };
                        timeout.as_mut().reset(deadline);
                    },
                    None=>receiving=false,
                },
                outcome=&mut future=>{
                    execution.release_warmup();
                    while let Ok(event)=rx.try_recv(){self.observe(id,event,&mut execution.tokens).await?;}
                    return Ok(Attempt::Outcome(outcome));
                },
                ()=&mut timeout,if !approval_pending=>break Ok(Attempt::Outcome(AgentOutcome::Failed{reason:"agent inactivity timeout".into(),retryable:true,kind:FailureKind::Timeout})),
            }
        };
        cancel.cancel();
        let mut persist_error = None;
        let cleanup = async {
            loop {
                tokio::select! {
                    event = rx.recv(), if receiving => match event {
                        Some(event) => if let Err(error) = self.observe(id, event, &mut execution.tokens).await { persist_error.get_or_insert(error); },
                        None => receiving = false,
                    },
                    _ = &mut future => break,
                }
            }
        };
        let cleaned = tokio::time::timeout(Duration::from_secs(5), cleanup)
            .await
            .is_ok();
        self.drain_attempt_events(id, rx, &mut execution.tokens, &mut persist_error)
            .await;
        if let Some(error) = persist_error {
            return Err(error);
        }
        if !cleaned {
            return self.fail_cleanup(id, generation);
        }
        execution.release_warmup();
        interrupted
    }

    fn attempt_steering(&self, session_enabled: bool) -> (bool, Option<&'static str>, bool) {
        let backend_steer = self.backend.supports_steer();
        let can_steer = backend_steer && !session_enabled;
        let reason = if !backend_steer {
            Some("backend does not support steering")
        } else if session_enabled {
            Some("agent session does not support steering")
        } else {
            None
        };
        (can_steer, reason, !can_steer)
    }

    async fn drain_attempt_events(
        &self,
        id: &str,
        mut rx: mpsc::Receiver<AgentEvent>,
        tokens: &mut Option<u64>,
        persist_error: &mut Option<String>,
    ) {
        rx.close();
        while let Ok(event) = rx.try_recv() {
            if let Err(error) = self.observe(id, event, tokens).await {
                persist_error.get_or_insert(error);
            }
        }
    }

    fn fail_cleanup(&self, id: &str, generation: u32) -> Result<Attempt, String> {
        self.clear_restart(id, generation);
        self.record(RunEvent::Limit {
            message: format!("{id}: backend cleanup exceeded five seconds"),
        })?;
        Ok(Attempt::Outcome(AgentOutcome::Failed {
            reason: "backend did not finish cleanup before the deadline".into(),
            kind: FailureKind::Timeout,
            retryable: false,
        }))
    }

    fn reserve(
        &self,
        spec: &AgentSpec,
        session_turn: Option<(&str, bool)>,
    ) -> Result<Reservation, String> {
        let mut state = self.state.lock().map_err(|_| "scheduler lock poisoned")?;
        if self.cancel.is_cancelled() {
            return Ok(Reservation::Stopped);
        }
        if state.count >= self.limits.max_agents {
            self.record(RunEvent::Limit {
                message: format!("agent limit {} reached", self.limits.max_agents),
            })?;
            return Err("agent limit reached".into());
        }
        let repository = if spec.sandbox == wf_core::SandboxMode::ReadOnly {
            self.repository_state.as_deref()
        } else {
            None
        };
        let context = session_turn.map(|(key, _)| key);
        let base = agent_key_with_context(spec, 0, repository, context);
        let occurrence = state.occurrences.get(&base).copied().unwrap_or_default();
        let key = agent_key_with_context(spec, occurrence, repository, context);
        let mut reuse = self.reuse.lock().map_err(|_| "reuse lock poisoned")?;
        let cached = reuse
            .as_ref()
            .filter(|_| session_turn.is_none_or(|(_, reusable)| reusable))
            .map_or(ReuseDecision::Run, |policy| policy.reusable(&key, spec));
        if cached == ReuseDecision::Run && self.budget_exhausted() {
            self.record(RunEvent::Limit {
                message: "token budget exhausted".into(),
            })?;
            return Err("token budget exhausted".into());
        }
        let next_id = state
            .next_id
            .checked_add(1)
            .ok_or("agent id counter exhausted")?;
        let count = state.count + 1;
        if count == self.limits.large_warning.saturating_add(1) {
            self.record(RunEvent::Limit {
                message: format!(
                    "large workflow: more than {} agents",
                    self.limits.large_warning
                ),
            })?;
        }
        state.count = count;
        state.occurrences.insert(base, occurrence + 1);
        state.next_id = next_id;
        if let Some(policy) = reuse.as_mut() {
            if let ReuseDecision::Reuse(outcome) = cached {
                return Ok(Reservation::Reused {
                    id: policy.source_id(&key).ok_or("cache origin missing")?,
                    key,
                    outcome,
                });
            }
            policy.mark_started(spec);
        }
        Ok(Reservation::Started {
            id: format!("agent-{next_id}"),
            key,
        })
    }

    async fn run_attempts(
        &self,
        id: &str,
        mut spec: AgentSpec,
        validator: Option<&jsonschema::JSONSchema>,
        execution: &mut AgentExecution,
        dispatch: &mut Dispatch<'_>,
    ) -> Result<AgentOutcome, String> {
        let (_lease, mut directive) = self.register_control(id, spec.phase.clone())?;
        let original_prompt = spec.prompt.clone();
        let mut retries = RetryCounts::default();
        let mut attempt = 1;
        let mut retry_reason = None;
        Ok(loop {
            let permit = match self.permit_for_attempt(execution, &mut directive).await? {
                PermitWait::Acquired(permit) => permit,
                PermitWait::Outcome(outcome) => {
                    execution.release_warmup();
                    break outcome;
                }
                PermitWait::Restart => {
                    execution.release_warmup();
                    self.clear_restart(id, attempt);
                    retry_reason = Some(RESTART_REASON.into());
                    continue;
                }
            };
            if let Some(outcome) = self.exhausted_attempt()? {
                execution.release_warmup();
                break outcome;
            }
            self.apply_pending_overrides(id, &mut spec).await?;
            if let Some(reason) = retry_reason.take() {
                attempt += 1;
                self.begin_generation(id, attempt)?;
                self.team_live_update_generation(id, attempt);
                self.record(RunEvent::Retry {
                    id: id.into(),
                    attempt,
                    reason,
                })?;
            }
            let attempted = match self
                .attempt(
                    id,
                    attempt,
                    spec.clone(),
                    &mut directive,
                    execution,
                    dispatch,
                )
                .await
            {
                Ok(attempted) => attempted,
                Err(error) => {
                    execution.release_warmup();
                    return Err(error);
                }
            };
            execution.release_warmup();
            let outcome = match attempted {
                Attempt::Outcome(outcome) => outcome,
                Attempt::Restart => {
                    self.clear_restart(id, attempt);
                    retry_reason = Some(RESTART_REASON.into());
                    continue;
                }
            };
            if let Some(directive) = self.pending_directive(id, attempt)? {
                match directive {
                    AgentDirective::Stop => break AgentOutcome::Stopped,
                    AgentDirective::Restart => {
                        self.clear_restart(id, attempt);
                        retry_reason = Some(RESTART_REASON.into());
                        continue;
                    }
                    AgentDirective::None => {}
                }
            }
            let step = self.next_attempt(
                id,
                outcome,
                &mut spec,
                (!dispatch.enabled).then_some(original_prompt.as_str()),
                validator,
                &mut retries,
            )?;
            match self
                .advance_attempt(id, attempt, permit, step, &mut directive, execution)
                .await?
            {
                AttemptFlow::Complete(outcome) => break outcome,
                AttemptFlow::Stop => break AgentOutcome::Stopped,
                AttemptFlow::Restart => {
                    self.clear_restart(id, attempt);
                    retry_reason = Some(RESTART_REASON.into());
                }
                AttemptFlow::Retry(reason) => retry_reason = Some(reason),
                AttemptFlow::Timeout => break AgentExecution::timeout(),
            }
        })
    }

    async fn advance_attempt(
        &self,
        id: &str,
        generation: u32,
        permit: Permit,
        step: AttemptResult,
        directive: &mut watch::Receiver<AgentDirective>,
        execution: &AgentExecution,
    ) -> Result<AttemptFlow, String> {
        match step {
            AttemptResult::Finish(outcome) => {
                drop(permit);
                Ok(match self.finish_action(id, generation, outcome)? {
                    FinishAction::Complete(outcome) => AttemptFlow::Complete(outcome),
                    FinishAction::Stop => AttemptFlow::Stop,
                    FinishAction::Restart => AttemptFlow::Restart,
                })
            }
            AttemptResult::Retry { reason, delay } => {
                drop(permit);
                if delay.is_zero() || self.budget_exhausted() {
                    return Ok(AttemptFlow::Retry(reason));
                }
                Ok(
                    match self
                        .wait_for_retry(id, generation, reason, delay, directive, execution)
                        .await?
                    {
                        RetryWait::Retry(reason) => AttemptFlow::Retry(reason),
                        RetryWait::Stop => AttemptFlow::Stop,
                        RetryWait::Timeout => AttemptFlow::Timeout,
                    },
                )
            }
            AttemptResult::Quota {
                outcome,
                reset_utc_ms,
            } => {
                drop(permit);
                let failure = QuotaFailure {
                    outcome,
                    reset_utc_ms,
                };
                match self
                    .handle_usage_limit(id, generation, failure, directive, execution)
                    .await?
                {
                    QuotaOutcome::Retry(reason) => Ok(AttemptFlow::Retry(reason)),
                    QuotaOutcome::Finish(outcome) => {
                        Ok(match self.finish_action(id, generation, outcome)? {
                            FinishAction::Complete(outcome) => AttemptFlow::Complete(outcome),
                            FinishAction::Stop => AttemptFlow::Stop,
                            FinishAction::Restart => AttemptFlow::Restart,
                        })
                    }
                    QuotaOutcome::Stop => Ok(AttemptFlow::Stop),
                    QuotaOutcome::Restart => Ok(AttemptFlow::Restart),
                    QuotaOutcome::Timeout => Ok(AttemptFlow::Timeout),
                }
            }
        }
    }

    fn quota_now_ms(&self) -> u64 {
        self.quota_epoch_ms.saturating_add(
            u64::try_from(self.team_clock.elapsed().as_millis()).unwrap_or(u64::MAX),
        )
    }

    fn quota_owner_valid(&self, id: &str, generation: u32) -> bool {
        match self.inspect_agent(id, generation) {
            Ok(status) => !matches!(
                status.state.as_str(),
                "stopping" | "restarting" | "finishing"
            ),
            Err(_) => false,
        }
    }

    fn cancel_armed_quota(&self) {
        let mut armed = false;
        if let Ok(mut state) = self.pause_changes.lock() {
            armed = state.armed.take().is_some();
        }
        if armed && let Some(wake) = &self.quota_wake {
            wake.cancel();
        }
    }

    fn note_progress(&self) {
        if let Ok(mut state) = self.pause_changes.lock() {
            state.resets_without_progress = 0;
        }
        if let Some(wake) = &self.quota_wake {
            wake.progress();
        }
    }

    fn quota_wait_state(
        &self,
        id: &str,
        generation: u32,
        reset_utc_ms: u64,
    ) -> Result<QuotaWaitState, String> {
        let state = self
            .pause_changes
            .lock()
            .map_err(|_| "pause lock poisoned".to_string())?;
        Ok(match state.reason {
            PauseReason::Manual => QuotaWaitState::Manual,
            PauseReason::Running => QuotaWaitState::Resumed,
            PauseReason::Quota => match &state.armed {
                Some(armed)
                    if armed.agent_id == id
                        && armed.generation == generation
                        && armed.reset_utc_ms == reset_utc_ms =>
                {
                    QuotaWaitState::Armed
                }
                _ => QuotaWaitState::Cancelled,
            },
        })
    }

    fn quota_pause_without_arm(
        &self,
        id: &str,
        reset_utc_ms: u64,
        detail: &str,
    ) -> Result<(), String> {
        self.set_pause(true, PauseReason::Quota);
        self.record(RunEvent::Limit {
            message: format!(
                "API usage limit reached; run paused automatically; {detail} ({id}, provider reset_utc_ms={reset_utc_ms})"
            ),
        })
    }

    fn arm_quota_wake(
        &self,
        wake: &Arc<dyn crate::QuotaWake>,
        id: &str,
        generation: u32,
        reset_utc_ms: u64,
    ) -> Result<QuotaArm, String> {
        let mut state = self
            .pause_changes
            .lock()
            .map_err(|_| "pause lock poisoned".to_string())?;
        if state.reason == PauseReason::Manual {
            return Ok(QuotaArm::Manual);
        }
        if self.cancel.is_cancelled() {
            return Ok(QuotaArm::NotArmed);
        }
        if state.resets_without_progress >= 1 {
            state.resets_without_progress = 2;
            state.armed = None;
            state.reason = PauseReason::Manual;
            wake.cancel();
            self.record(RunEvent::Limit {
                message: format!(
                    "{id}: quota auto-resume requires manual control after two consecutive resets without progress"
                ),
            })?;
            if self.record(RunEvent::Paused { paused: true }).is_ok() {
                self.paused.send_replace(true);
                self.pause_epoch
                    .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
            }
            return Ok(QuotaArm::Manual);
        }
        state.resets_without_progress = state.resets_without_progress.saturating_add(1);
        state.reason = PauseReason::Quota;
        if self.record(RunEvent::Paused { paused: true }).is_ok() {
            self.paused.send_replace(true);
            self.pause_epoch
                .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
        }
        self.record(RunEvent::Limit {
            message: format!(
                "API usage limit reached; quota pause armed at {reset_utc_ms} ms UTC from structured provider reset ({id})"
            ),
        })?;
        match wake.arm(reset_utc_ms, id) {
            Ok(true) => {
                state.armed = Some(ArmedQuota {
                    agent_id: id.into(),
                    generation,
                    reset_utc_ms,
                });
                if let Err(error) = self.record(RunEvent::Limit {
                    message: format!("quota wake armed for {id} at {reset_utc_ms} ms UTC"),
                }) {
                    state.armed = None;
                    wake.cancel();
                    return Err(error);
                }
                Ok(QuotaArm::Armed)
            }
            Ok(false) => {
                self.record(RunEvent::Limit {
                    message: format!("{id}: quota wake was not armed; resume manually"),
                })?;
                Ok(QuotaArm::NotArmed)
            }
            Err(error) => {
                self.record(RunEvent::Limit {
                    message: format!("{id}: quota wake arming failed: {error}; resume manually"),
                })?;
                Ok(QuotaArm::NotArmed)
            }
        }
    }

    fn complete_quota_due(
        &self,
        id: &str,
        generation: u32,
        reset_utc_ms: u64,
    ) -> Result<bool, String> {
        let mut state = self
            .pause_changes
            .lock()
            .map_err(|_| "pause lock poisoned".to_string())?;
        let matches = state.reason == PauseReason::Quota
            && state.armed.as_ref().is_some_and(|armed| {
                armed.agent_id == id
                    && armed.generation == generation
                    && armed.reset_utc_ms == reset_utc_ms
            });
        if !matches {
            return Ok(false);
        }
        state.armed = None;
        state.reason = PauseReason::Running;
        drop(state);
        self.record(RunEvent::Limit {
            message: format!("quota reset reached at {reset_utc_ms} ms UTC; resuming {id}"),
        })?;
        if self.record(RunEvent::Paused { paused: false }).is_ok() {
            self.paused.send_replace(false);
            self.pause_epoch
                .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
        }
        Ok(true)
    }

    async fn handle_usage_limit(
        &self,
        id: &str,
        generation: u32,
        failure: QuotaFailure,
        directive: &mut watch::Receiver<AgentDirective>,
        execution: &AgentExecution,
    ) -> Result<QuotaOutcome, String> {
        if self.cancel.is_cancelled() || execution.scope.is_cancelled() {
            return Ok(QuotaOutcome::Stop);
        }
        let reset_utc_ms = failure.reset_utc_ms;
        let Some(wake) = self.quota_wake.clone() else {
            self.quota_pause_without_arm(id, reset_utc_ms, "auto-resume is not opted in")?;
            return Ok(QuotaOutcome::Finish(failure.outcome));
        };
        if !execution.quota_safe {
            self.quota_pause_without_arm(
                id,
                reset_utc_ms,
                "attempt is not read-only without a session; resume manually",
            )?;
            return Ok(QuotaOutcome::Finish(failure.outcome));
        }
        if !self.quota_owner_valid(id, generation) {
            self.cancel_armed_quota();
            self.record(RunEvent::Limit {
                message: format!("{id}: quota auto-resume discarded for stale owner or attempt"),
            })?;
            return Ok(QuotaOutcome::Finish(failure.outcome));
        }
        let now = self.quota_now_ms();
        let reset_ok = reset_utc_ms > now && reset_utc_ms.saturating_sub(now) <= MAX_QUOTA_RESET_MS;
        if !reset_ok {
            self.quota_pause_without_arm(
                id,
                reset_utc_ms,
                "reset is unavailable, past, or more than 24 hours away; resume manually",
            )?;
            return Ok(QuotaOutcome::Finish(failure.outcome));
        }
        match self.arm_quota_wake(&wake, id, generation, reset_utc_ms)? {
            QuotaArm::Armed => {
                self.wait_for_quota_wake(id, generation, &failure, directive, execution)
                    .await
            }
            QuotaArm::NotArmed if self.cancel.is_cancelled() || execution.scope.is_cancelled() => {
                Ok(QuotaOutcome::Stop)
            }
            QuotaArm::Manual | QuotaArm::NotArmed => Ok(QuotaOutcome::Finish(failure.outcome)),
        }
    }

    async fn wait_for_quota_wake(
        &self,
        id: &str,
        generation: u32,
        failure: &QuotaFailure,
        directive: &mut watch::Receiver<AgentDirective>,
        execution: &AgentExecution,
    ) -> Result<QuotaOutcome, String> {
        let reset_utc_ms = failure.reset_utc_ms;
        let mut pause_epoch = self.pause_epoch.subscribe();
        loop {
            if self.cancel.is_cancelled() || execution.scope.is_cancelled() {
                self.cancel_armed_quota();
                return Ok(QuotaOutcome::Stop);
            }
            match *directive.borrow_and_update() {
                AgentDirective::Stop => {
                    self.cancel_armed_quota();
                    return Ok(QuotaOutcome::Stop);
                }
                AgentDirective::Restart => {
                    self.cancel_armed_quota();
                    return Ok(QuotaOutcome::Restart);
                }
                AgentDirective::None => {}
            }
            if !self.quota_owner_valid(id, generation) {
                self.cancel_armed_quota();
                self.record(RunEvent::Limit {
                    message: format!("{id}: quota owner changed; auto-resume cancelled"),
                })?;
                return Ok(QuotaOutcome::Finish(failure.outcome.clone()));
            }
            match self.quota_wait_state(id, generation, reset_utc_ms)? {
                QuotaWaitState::Manual | QuotaWaitState::Cancelled => {
                    return Ok(QuotaOutcome::Finish(failure.outcome.clone()));
                }
                QuotaWaitState::Resumed => {
                    self.cancel_armed_quota();
                    return Ok(QuotaOutcome::Retry("quota pause resumed manually".into()));
                }
                QuotaWaitState::Armed => {}
            }
            if self.quota_now_ms() > reset_utc_ms.saturating_add(60_000) {
                self.cancel_armed_quota();
                self.record(RunEvent::Limit {
                    message: "Quota alarm was not confirmed in time. Resume manually.".into(),
                })?;
                return Ok(QuotaOutcome::Finish(failure.outcome.clone()));
            }
            if self.quota_wake.as_ref().is_some_and(|wake| wake.due()) {
                if self.complete_quota_due(id, generation, reset_utc_ms)? {
                    return Ok(QuotaOutcome::Retry("API usage limit reset reached".into()));
                }
                continue;
            }
            tokio::select! {
                biased;
                ()=AgentExecution::deadline(execution.deadline)=>{
                    self.cancel_armed_quota();
                    return Ok(QuotaOutcome::Timeout);
                }
                ()=execution.scope.cancelled()=>{
                    self.cancel_armed_quota();
                    return Ok(QuotaOutcome::Stop);
                }
                ()=self.cancel.cancelled()=>{
                    self.cancel_armed_quota();
                    return Ok(QuotaOutcome::Stop);
                }
                changed=directive.changed()=>{
                    changed.map_err(|_| "agent control closed".to_string())?;
                }
                changed=pause_epoch.changed()=>{
                    if changed.is_err() {
                        self.cancel_armed_quota();
                        return Ok(QuotaOutcome::Finish(failure.outcome.clone()));
                    }
                }
                ()=tokio::time::sleep(QUOTA_POLL_INTERVAL)=>{}
            }
        }
    }

    async fn apply_pending_overrides(&self, id: &str, spec: &mut AgentSpec) -> Result<(), String> {
        if let Some(overrides) = self.take_overrides(id)? {
            overrides.apply(spec);
            self.persist_event(RunEvent::AgentUpdate {
                id: id.into(),
                event: AgentEvent::Configured { overrides },
            })
            .await?;
        }
        Ok(())
    }

    fn finish_action(
        &self,
        id: &str,
        generation: u32,
        outcome: AgentOutcome,
    ) -> Result<FinishAction, String> {
        Ok(match self.commit_finish(id, generation)? {
            Some(AgentDirective::Stop) => FinishAction::Stop,
            Some(AgentDirective::Restart) => FinishAction::Restart,
            Some(AgentDirective::None) | None => FinishAction::Complete(outcome),
        })
    }

    async fn wait_for_retry(
        &self,
        id: &str,
        generation: u32,
        reason: String,
        delay: Duration,
        directive: &mut watch::Receiver<AgentDirective>,
        execution: &AgentExecution,
    ) -> Result<RetryWait, String> {
        Ok(
            match self.scoped_retry_delay(directive, delay, execution).await? {
                Some(AgentDirective::None) => RetryWait::Retry(reason),
                Some(AgentDirective::Stop) => RetryWait::Stop,
                Some(AgentDirective::Restart) => {
                    self.clear_restart(id, generation);
                    RetryWait::Retry(RESTART_REASON.into())
                }
                None => RetryWait::Timeout,
            },
        )
    }

    fn reduce_after_rate_limit(&self) -> Result<(), String> {
        if let Some((from, to)) = self.permits.reduce()? {
            let message = if from == to {
                format!("AIMD concurrency remains at {to} after rate limit")
            } else {
                format!("AIMD concurrency reduced from {from} to {to} after rate limit")
            };
            self.record(RunEvent::Limit { message })?;
        }
        Ok(())
    }

    fn next_attempt(
        &self,
        id: &str,
        outcome: AgentOutcome,
        spec: &mut AgentSpec,
        original_prompt: Option<&str>,
        validator: Option<&jsonschema::JSONSchema>,
        retries: &mut RetryCounts,
    ) -> Result<AttemptResult, String> {
        match outcome {
            AgentOutcome::Completed {
                text,
                value,
                worktree,
            } => {
                match validator
                    .map(|schema| validate_output(schema, &text, value))
                    .transpose()
                {
                    Ok(value) => {
                        self.note_progress();
                        if let Some((from, to)) = self.permits.complete()? {
                            self.record(RunEvent::Limit {
                                message: format!("AIMD concurrency increased from {from} to {to}"),
                            })?;
                        }
                        return Ok(AttemptResult::Finish(AgentOutcome::Completed {
                            text,
                            value,
                            worktree,
                        }));
                    }
                    Err(error) => {
                        let reason = format!("JSON validation failed: {error}");
                        if retries.schema >= 3 {
                            return Ok(AttemptResult::Finish(AgentOutcome::Failed {
                                reason,
                                kind: FailureKind::SchemaInvalid,
                                retryable: false,
                            }));
                        }
                        retries.schema += 1;
                        let correction = format!(
                            "{reason}\nReturn a JSON result matching the requested schema."
                        );
                        spec.prompt = match original_prompt {
                            Some(prompt) => format!("{prompt}\n{correction}"),
                            None => correction,
                        };
                        return Ok(AttemptResult::Retry {
                            reason,
                            delay: Duration::ZERO,
                        });
                    }
                }
            }
            AgentOutcome::Failed {
                ref reason,
                kind: FailureKind::RateLimit { retry_after_ms },
                retryable,
            } => {
                self.reduce_after_rate_limit()?;
                if retryable && retries.rate_limit < RATE_LIMIT_DELAYS.len() {
                    let delay = rate_delay(id, retries.rate_limit, retry_after_ms);
                    retries.rate_limit += 1;
                    return Ok(AttemptResult::Retry {
                        reason: reason.clone(),
                        delay,
                    });
                }
            }
            AgentOutcome::Failed {
                kind: FailureKind::UsageLimit { reset_utc_ms },
                ..
            } => {
                return Ok(AttemptResult::Quota {
                    outcome,
                    reset_utc_ms,
                });
            }
            AgentOutcome::Failed {
                kind: kind @ (FailureKind::QuotaExhausted | FailureKind::BalanceExhausted),
                ..
            } => {
                self.set_pause(true, PauseReason::Quota);
                let limit = if kind == FailureKind::BalanceExhausted {
                    "balance"
                } else {
                    "quota"
                };
                self.record(RunEvent::Limit {
                    message: format!("API {limit} exhausted; run paused automatically"),
                })?;
            }
            AgentOutcome::Failed {
                ref reason,
                retryable: true,
                ..
            } if retries.generic < 2 => {
                let delay = Duration::from_secs(1 << retries.generic);
                retries.generic += 1;
                return Ok(AttemptResult::Retry {
                    reason: reason.clone(),
                    delay,
                });
            }
            _ => {}
        }
        Ok(AttemptResult::Finish(outcome))
    }

    async fn acquire_allowed(&self, scope: &CancellationToken) -> Result<Option<Permit>, String> {
        loop {
            if !tokio::select! { () = scope.cancelled() => false, ready = self.unpaused() => ready }
            {
                return Ok(None);
            }
            let permit = tokio::select! {
                biased;
                () = scope.cancelled() => return Ok(None),
                () = self.cancel.cancelled() => return Ok(None),
                permit = self.permits.acquire() => permit?,
            };
            if !self.is_paused() {
                return Ok(Some(permit));
            }
        }
    }

    async fn permit_for_attempt(
        &self,
        execution: &mut AgentExecution,
        directive: &mut watch::Receiver<AgentDirective>,
    ) -> Result<PermitWait, String> {
        if let Some(permit) = execution.first_permit.take()
            && !self.is_paused()
            && !self.cancel.is_cancelled()
            && !execution.scope.is_cancelled()
        {
            return Ok(PermitWait::Acquired(permit));
        }
        let acquire = self.acquire_allowed(&execution.scope);
        tokio::pin!(acquire);
        loop {
            match *directive.borrow_and_update() {
                AgentDirective::Stop => return Ok(PermitWait::Outcome(AgentOutcome::Stopped)),
                AgentDirective::Restart => return Ok(PermitWait::Restart),
                AgentDirective::None => {}
            }
            tokio::select! {
                biased;
                () = AgentExecution::deadline(execution.deadline) => {
                    return Ok(PermitWait::Outcome(AgentExecution::timeout()));
                }
                changed = directive.changed() => {
                    changed.map_err(|_| "agent control closed")?;
                }
                permit = &mut acquire => {
                    return Ok(match permit? {
                        Some(permit) => PermitWait::Acquired(permit),
                        None => PermitWait::Outcome(AgentOutcome::Stopped),
                    });
                }
            }
        }
    }

    async fn scoped_retry_delay(
        &self,
        directive: &mut watch::Receiver<AgentDirective>,
        delay: Duration,
        execution: &AgentExecution,
    ) -> Result<Option<AgentDirective>, String> {
        tokio::select! {
            biased;
            () = AgentExecution::deadline(execution.deadline) => Ok(None),
            () = execution.scope.cancelled() => Ok(Some(AgentDirective::Stop)),
            result = self.retry_delay(directive, delay) => result.map(Some),
        }
    }

    fn budget_exhausted(&self) -> bool {
        self.budget.is_some_and(|total| self.spent() >= total)
    }

    fn exhausted_attempt(&self) -> Result<Option<AgentOutcome>, String> {
        if !self.budget_exhausted() {
            return Ok(None);
        }
        self.record(RunEvent::Limit {
            message: "token budget exhausted before agent attempt".into(),
        })?;
        Ok(Some(AgentOutcome::Failed {
            reason: "token budget exhausted".into(),
            kind: FailureKind::Budget,
            retryable: false,
        }))
    }

    async fn retry_delay(
        &self,
        directive: &mut watch::Receiver<AgentDirective>,
        delay: Duration,
    ) -> Result<AgentDirective, String> {
        tokio::select! {
            biased;
            () = self.cancel.cancelled() => Ok(AgentDirective::Stop),
            changed = directive.changed() => {
                changed.map_err(|_| "agent control closed")?;
                Ok(*directive.borrow_and_update())
            }
            () = tokio::time::sleep(delay) => Ok(AgentDirective::None),
        }
    }

    fn remember_worktree(&self, outcome: &AgentOutcome) -> Result<(), String> {
        if let AgentOutcome::Completed {
            worktree: Some(tree),
            ..
        } = outcome
        {
            self.worktrees
                .lock()
                .map_err(|_| "worktree registry lock poisoned")?
                .insert(tree.path.clone(), tree.clone());
        }
        Ok(())
    }

    fn known_worktree(&self, path: &str) -> Result<wf_core::WorktreeInfo, HostError> {
        self.worktrees
            .lock()
            .map_err(|_| HostError::Fatal("worktree registry lock poisoned".into()))?
            .get(std::path::Path::new(path))
            .cloned()
            .ok_or_else(|| HostError::Catchable("worktree is not registered for this run".into()))
    }

    async fn read_repository(&self, request: crate::RepoRequest) -> Result<Value, HostError> {
        use crate::repo::ReservedRead;
        // Authorize the actual worktree for this run before returning even a recorded observation.
        let tree = match &request {
            crate::RepoRequest::WorktreeDiff { path, max_bytes } => {
                Some((self.known_worktree(path)?, *max_bytes))
            }
            _ => None,
        };
        let reservation = self.repo.lock().await.reserve(&request)?;
        let key = match reservation {
            ReservedRead::Replay(result) => return result.map_err(HostError::Catchable),
            ReservedRead::Live(key) => key,
        };
        let provider = self
            .repo_provider
            .as_deref()
            .ok_or_else(|| HostError::Catchable("repo provider unavailable".into()))?;
        let result = if let Some((tree, maximum)) = tree {
            provider.worktree_diff(tree, maximum).await
        } else {
            provider.read(request).await
        };
        let record = self.repo.lock().await.record(key, result)?;
        if let Some(sink) = self.sink.as_deref() {
            sink.record_host_read_async(record.clone())
                .await
                .map_err(HostError::Fatal)?;
        }
        record.result.map_err(HostError::Catchable)
    }

    fn team_now_ms(&self) -> u64 {
        let elapsed = self.team_clock.elapsed().as_millis();
        u64::try_from(elapsed).unwrap_or(u64::MAX)
    }

    fn validate_team_plan_ceiling(&self, request: &Value) -> Result<(), HostError> {
        if self.ceiling != wf_core::SandboxMode::ReadOnly {
            return Ok(());
        }
        let op = request.get("op").and_then(Value::as_str);
        let tasks = match op {
            Some("create") if request.get("plan").is_some() => request.get("tasks"),
            Some("revise") => request.get("plan").and_then(|plan| plan.get("tasks")),
            _ => None,
        };
        let writes = tasks.and_then(Value::as_array).is_some_and(|tasks| {
            tasks
                .iter()
                .any(|task| task.get("write").and_then(Value::as_bool) == Some(true))
        });
        if writes {
            return Err(HostError::Catchable(
                "team plan exceeds read-only sandbox ceiling".into(),
            ));
        }
        Ok(())
    }

    async fn apply_team(&self, actor: String, request: Value) -> Result<Value, HostError> {
        let op = request.get("op").and_then(Value::as_str).map(str::to_owned);
        let mut result = self.apply_team_board(actor, request).await?;
        if op.as_deref() == Some("send") {
            team_live::deliver_send(self, &mut result).await?;
        }
        Ok(result)
    }

    async fn apply_team_board(&self, actor: String, request: Value) -> Result<Value, HostError> {
        crate::team_host::validate_call(&actor, &request).map_err(HostError::Catchable)?;
        self.validate_team_plan_ceiling(&request)?;
        let _serialized = self.team_ops.lock().await;
        let is_create = request.get("op").and_then(Value::as_str) == Some("create");
        let existing_plan = {
            let plan = self
                .team_plan
                .lock()
                .map_err(|_| HostError::Fatal("team plan lock poisoned".into()))?;
            plan.clone()
        };
        let (result, next, snapshot, new_plan, public) = {
            let board = self.team.lock().await;
            if is_create && let Some(plan) = existing_plan.as_ref() {
                return if plan == &request {
                    Ok(board.public_board())
                } else {
                    Err(HostError::Catchable(
                        "team create plan does not match recovered plan".into(),
                    ))
                };
            }
            let mut next = board.clone();
            let result = next
                .apply(&actor, request.clone(), self.team_now_ms())
                .map_err(HostError::Catchable)?;
            if request.get("op").and_then(Value::as_str) == Some("resumePlan") {
                return Ok(result);
            }
            let snapshot_plan = if is_create {
                Some(request.clone())
            } else {
                existing_plan
            };
            let plan = snapshot_plan
                .as_ref()
                .ok_or_else(|| HostError::Catchable("team is not initialized".into()))?;
            let snapshot =
                crate::team_host::encode_snapshot(&next, plan).map_err(HostError::Catchable)?;
            let public = next.public_board();
            let new_plan = is_create.then_some(request);
            (result, next, snapshot, new_plan, public)
        };
        if let Some(sink) = self.sink.as_deref()
            && let Err(error) = sink.record_host_read_async(snapshot).await
        {
            self.fail(error.clone());
            return Err(HostError::Fatal(error));
        }
        {
            let mut board = self.team.lock().await;
            *board = next;
            if let Some(request) = new_plan {
                *self
                    .team_plan
                    .lock()
                    .map_err(|_| HostError::Fatal("team plan lock poisoned".into()))? =
                    Some(request);
            }
        }
        self.team_live_reconcile(&public);
        Ok(result)
    }

    async fn agent(
        &self,
        spec: AgentSpec,
        scope: CancellationToken,
    ) -> Result<AgentReport, String> {
        self.agent_turn(spec, scope, None).await
    }

    async fn agent_turn(
        &self,
        spec: AgentSpec,
        scope: CancellationToken,
        conversation: Option<ConversationTurn<'_>>,
    ) -> Result<AgentReport, String> {
        self.agent_turn_core(spec, scope, conversation, None).await
    }

    async fn admit_warmup(
        &self,
        spec: &mut AgentSpec,
        scope: &CancellationToken,
        session_key: Option<&str>,
    ) -> Result<warmup::Admission, String> {
        if spec.phase.is_none() {
            spec.phase.clone_from(
                &self
                    .state
                    .lock()
                    .map_err(|_| "scheduler lock poisoned")?
                    .phase,
            );
        }
        if self.cache_warmup {
            let session = session_key;
            let key = warmup::compatibility_key(spec, self.repository_state.as_deref(), session)?;
            return self.warmups.acquire(key, &self.cancel, scope).await;
        }
        Ok(warmup::Admission::Proceed)
    }
    async fn agent_turn_core(
        &self,
        mut spec: AgentSpec,
        scope: CancellationToken,
        conversation: Option<ConversationTurn<'_>>,
        team: Option<&team_live::TeamBinding>,
    ) -> Result<AgentReport, String> {
        crate::runtime::validate_stall_ms(spec.stall_ms)?;
        crate::runtime::validate_timeout_ms(spec.timeout_ms)?;
        if self.cancel.is_cancelled() || scope.is_cancelled() {
            return Ok(AgentReport::stopped());
        }
        let validator = spec
            .schema
            .as_ref()
            .map(crate::schema::compile)
            .transpose()?;
        let warmup_guard = match self
            .admit_warmup(
                &mut spec,
                &scope,
                conversation.as_ref().map(|turn| turn.key),
            )
            .await?
        {
            warmup::Admission::Guard(guard) => Some(guard),
            warmup::Admission::Proceed => None,
            warmup::Admission::Stopped => return Ok(AgentReport::stopped()),
        };
        let Some(permit) = self.acquire_allowed(&scope).await? else {
            return Ok(AgentReport::stopped());
        };
        let (id, key) = match self.reserve(
            &spec,
            conversation.as_ref().map(|turn| (turn.key, turn.reusable)),
        )? {
            Reservation::Stopped => return Ok(AgentReport::stopped()),
            Reservation::Reused { id, key, outcome } => {
                self.remember_worktree(&outcome)?;
                let report = AgentReport::from_outcome(&outcome, Some(id.clone()), Some(0), true);
                self.persist_event(RunEvent::AgentReused { id, key, outcome })
                    .await?;
                return Ok(report);
            }
            Reservation::Started { id, key } => {
                if let Some(binding) = team
                    && !self.team_live_bind_agent(&binding.key, &id, 1)?
                {
                    return Ok(AgentReport::stopped());
                }
                (id, key)
            }
        };
        if let Some((target, overrides)) = &self.rerun_override
            && *target == key
        {
            overrides.apply(&mut spec);
        }
        spec.agent_id = Some(id.clone());
        self.persist_event(RunEvent::AgentStarted {
            id: id.clone(),
            key,
            spec: Box::new(spec.clone()),
            attempt: 1,
            defaults: self.defaults.clone(),
        })
        .await?;
        let mut standalone = None;
        let supports_sessions = self.backend.capabilities().sessions;
        let enabled = supports_sessions && (conversation.is_some() || validator.is_some());
        let quota_safe = spec.sandbox == wf_core::SandboxMode::ReadOnly
            && spec.isolation.is_none()
            && conversation.is_none()
            && !enabled;
        let mut execution = AgentExecution {
            scope,
            deadline: spec
                .timeout_ms
                .and_then(|ms| tokio::time::Instant::now().checked_add(Duration::from_millis(ms))),
            tokens: None,
            first_permit: Some(permit),
            quota_safe,
            warmup: warmup_guard,
        };
        let mut dispatch = match conversation {
            Some(turn) => Dispatch {
                session: turn.session,
                enabled,
                restore: turn.restore,
            },
            None => Dispatch {
                session: &mut standalone,
                enabled,
                restore: Ok(None),
            },
        };
        let outcome = self
            .run_attempts(&id, spec, validator.as_ref(), &mut execution, &mut dispatch)
            .await;
        execution.release_warmup();
        let final_outcome = self.finish_standalone(&id, standalone, outcome).await?;
        self.finish_turn(id, final_outcome, execution.tokens).await
    }
    async fn finish_turn(
        &self,
        id: String,
        final_outcome: AgentOutcome,
        tokens: Option<u64>,
    ) -> Result<AgentReport, String> {
        self.remember_worktree(&final_outcome)?;
        let report = AgentReport::from_outcome(&final_outcome, Some(id.clone()), tokens, false);
        self.persist_event(RunEvent::AgentFinished {
            id,
            outcome: final_outcome,
        })
        .await?;
        Ok(report)
    }

    async fn finish_standalone(
        &self,
        id: &str,
        session: Option<Box<dyn AgentSession>>,
        outcome: Result<AgentOutcome, String>,
    ) -> Result<AgentOutcome, String> {
        let Some(session) = session else {
            return outcome;
        };
        let successful = matches!(outcome, Ok(AgentOutcome::Completed { .. }));
        let finalized = session.finish(successful).await;
        if let Err(reason) = &finalized {
            self.persist_event(RunEvent::AgentUpdate {
                id: id.into(),
                event: AgentEvent::Diagnostic {
                    message: reason.clone(),
                },
            })
            .await?;
            if successful {
                return Ok(AgentOutcome::Failed {
                    reason: reason.clone(),
                    retryable: false,
                    kind: FailureKind::Generic,
                });
            }
        }
        Ok(match (outcome?, finalized.ok().flatten()) {
            (AgentOutcome::Completed { text, value, .. }, Some(worktree)) => {
                AgentOutcome::Completed {
                    text,
                    value,
                    worktree: Some(worktree),
                }
            }
            (outcome, _) => outcome,
        })
    }
}

impl EngineHost for Scheduler {
    fn open_session(
        self: Arc<Self>,
        request: AgentRequest,
    ) -> wf_core::BackendFuture<'static, Result<Arc<dyn crate::EngineSession>, HostError>> {
        Box::pin(async move {
            let spec = self
                .resolve_request(request)
                .await
                .map_err(HostError::Catchable)?;
            self.open_resolved_session(spec).await
        })
    }

    fn open_resolved_session(
        self: Arc<Self>,
        spec: AgentSpec,
    ) -> wf_core::BackendFuture<'static, Result<Arc<dyn crate::EngineSession>, HostError>> {
        Box::pin(async move { conversation::open(self, spec) })
    }

    fn workflow_stop_token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    fn child_event(&self, event: RunEvent) -> wf_core::PersistFuture<'_> {
        Box::pin(self.persist_event(event))
    }

    fn repo_read(&self, request: crate::RepoRequest) -> crate::runtime::HostReadFuture<'_> {
        Box::pin(self.read_repository(request))
    }

    fn team_request(&self, actor: String, request: Value) -> crate::runtime::HostReadFuture<'_> {
        Box::pin(self.apply_team(actor, request))
    }

    fn resolve_agent(&self, request: AgentRequest) -> Result<AgentSpec, String> {
        Self::resolve_agent(self, request)
    }
    fn resolve_agent_async(
        &self,
        request: AgentRequest,
    ) -> Pin<Box<dyn Future<Output = Result<AgentSpec, String>> + Send + '_>> {
        Box::pin(self.resolve_request(request))
    }

    fn load_workflow_async(
        &self,
        reference: crate::WorkflowRef,
    ) -> Pin<Box<dyn Future<Output = Result<crate::LoadedChild, String>> + Send + '_>> {
        Box::pin(async move {
            let source = self
                .workflows
                .clone()
                .ok_or("workflow source unavailable")?;
            tokio::task::spawn_blocking(move || source.load(&reference))
                .await
                .map_err(|e| e.to_string())?
        })
    }

    fn load_workflow(&self, reference: &crate::WorkflowRef) -> Result<crate::LoadedChild, String> {
        self.workflows
            .as_ref()
            .ok_or("workflow source unavailable")?
            .load(reference)
    }
    fn start_agent(
        &self,
        request: AgentRequest,
    ) -> Pin<Box<dyn Future<Output = Result<Value, String>> + Send + '_>> {
        Box::pin(async move {
            self.start_report(request, CancellationToken::new())
                .await
                .map(AgentReport::into_legacy)
                .map_err(HostError::message)
        })
    }

    fn start_resolved_agent(
        &self,
        spec: AgentSpec,
    ) -> Pin<Box<dyn Future<Output = Result<Value, String>> + Send + '_>> {
        Box::pin(async move {
            self.start_resolved_report(spec, CancellationToken::new())
                .await
                .map(AgentReport::into_legacy)
                .map_err(HostError::message)
        })
    }

    fn start_report(
        &self,
        request: AgentRequest,
        scope: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<AgentReport, HostError>> + Send + '_>> {
        Box::pin(async move {
            let spec = self
                .resolve_request(request)
                .await
                .map_err(HostError::Catchable)?;
            self.start_resolved_report(spec, scope).await
        })
    }

    fn start_resolved_report(
        &self,
        spec: AgentSpec,
        scope: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<AgentReport, HostError>> + Send + '_>> {
        Box::pin(async move {
            self.agent(spec, scope)
                .await
                .map_err(|error| match self.failure() {
                    Some(message) => HostError::Fatal(message),
                    None => HostError::Catchable(error),
                })
        })
    }

    fn start_team_report(
        &self,
        request: AgentRequest,
        scope: CancellationToken,
        context: crate::runtime::TeamContext,
    ) -> Pin<Box<dyn Future<Output = Result<AgentReport, HostError>> + Send + '_>> {
        Box::pin(async move {
            let spec = self
                .resolve_request(request)
                .await
                .map_err(HostError::Catchable)?;
            team_live::start(self, spec, scope, context).await
        })
    }

    fn fatal(&self, message: &str) {
        self.fail(message.to_owned());
    }
    fn control_audit(&self, audit: wf_core::ControlAudit) -> wf_core::PersistFuture<'_> {
        Box::pin(self.persist_control_audit(audit))
    }

    fn phase(&self, title: &str) {
        if let Ok(mut state) = self.state.lock() {
            state.phase = Some(title.into());
        } else {
            self.fail("scheduler lock poisoned".into());
            return;
        }
        let _ = self.record(RunEvent::Phase {
            title: title.into(),
        });
    }
    fn log(&self, message: &str) {
        let _ = self.record(RunEvent::Log {
            message: message.into(),
        });
    }
    fn limit(&self, message: &str) {
        let _ = self.record(RunEvent::Limit {
            message: message.into(),
        });
    }
    fn spent(&self) -> u64 {
        self.usage_totals().total(self.budget_mode)
    }

    fn usage(&self) -> Value {
        self.usage_totals().breakdown()
    }
    fn stopped(&self) -> bool {
        self.cancel.is_cancelled()
    }
    fn failure(&self) -> Option<String> {
        self.failure.lock().map_or_else(
            |_| Some("scheduler failure lock poisoned".into()),
            |failure| failure.clone(),
        )
    }
}
