//! Process-independent concurrency, cancellation, retries, schema and token limits.
use crate::{AgentRequest, EngineHost, ReuseDecision, ReusePolicy};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fmt,
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Semaphore, mpsc, watch};
use tokio_util::sync::CancellationToken;
use wf_core::{
    AgentBackend, AgentEvent, AgentKey, AgentOutcome, AgentSpec, Limits, RunEvent, agent_key,
};

pub use wf_core::EventSink;

#[derive(Debug, Default)]
struct State {
    count: usize,
    next_id: usize,
    occurrences: BTreeMap<AgentKey, u32>,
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
    spent: AtomicU64,
    permits: Arc<Semaphore>,
    paused: watch::Sender<bool>,
    cancel: CancellationToken,
    state: Mutex<State>,
    events: Mutex<Vec<RunEvent>>,
    sink: Option<Arc<dyn EventSink>>,
    failure: Mutex<Option<String>>,
    pause_changes: Mutex<()>,
    reuse: Mutex<Option<ReusePolicy>>,
    controls: Mutex<BTreeMap<String, watch::Sender<AgentDirective>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AgentDirective {
    None,
    Stop,
    Restart,
}
enum Attempt {
    Outcome(AgentOutcome),
    Restart,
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
struct ControlLease<'a> {
    id: &'a str,
    controls: &'a Mutex<BTreeMap<String, watch::Sender<AgentDirective>>>,
}
impl Drop for ControlLease<'_> {
    fn drop(&mut self) {
        if let Ok(mut controls) = self.controls.lock() {
            controls.remove(self.id);
        }
    }
}

impl fmt::Debug for Scheduler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scheduler")
            .field("limits", &self.limits)
            .field("budget", &self.budget)
            .field("spent", &self.spent())
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
struct NoExternalSchemas;

fn validate_local_references(schema: &Value) -> Result<(), String> {
    let mut pending = vec![schema];
    while let Some(value) = pending.pop() {
        match value {
            Value::Object(object) => {
                for (key, value) in object {
                    if matches!(key.as_str(), "$ref" | "$dynamicRef" | "$recursiveRef")
                        && let Some(reference) = value.as_str()
                        && !reference.starts_with('#')
                    {
                        return Err("external schema retrieval is unavailable; use local fragment references".into());
                    }
                    match key.as_str() {
                        "properties" | "patternProperties" | "definitions" | "$defs"
                        | "dependentSchemas" | "dependencies" => {
                            if let Value::Object(schemas) = value {
                                pending.extend(schemas.values());
                            }
                        }
                        "allOf" | "anyOf" | "oneOf" | "prefixItems" => {
                            if let Value::Array(schemas) = value {
                                pending.extend(schemas);
                            }
                        }
                        "items"
                        | "additionalItems"
                        | "additionalProperties"
                        | "unevaluatedProperties"
                        | "unevaluatedItems"
                        | "contains"
                        | "propertyNames"
                        | "not"
                        | "if"
                        | "then"
                        | "else"
                        | "contentSchema" => pending.push(value),
                        _ => {}
                    }
                }
            }
            Value::Array(array) => pending.extend(array),
            _ => {}
        }
    }
    Ok(())
}
impl jsonschema::SchemaResolver for NoExternalSchemas {
    fn resolve(
        &self,
        _root: &Value,
        uri: &url::Url,
        _reference: &str,
    ) -> Result<Arc<Value>, jsonschema::SchemaResolverError> {
        Err(jsonschema::SchemaResolverError::msg(format!(
            "external schema retrieval is unavailable: {uri}"
        )))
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
        let mut spec = request.spec;
        if let Some(name) = &spec.agent_type {
            let def = self
                .agent_types
                .as_ref()
                .ok_or("agent type registry unavailable")?
                .resolve(name)?;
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
        Ok(Self {
            defaults: backend.model_defaults(),
            configured_defaults: wf_core::config::AgentDefaults::default(),
            agent_types: None,
            ceiling: wf_core::SandboxMode::WorkspaceWrite,
            workflows: None,
            backend,
            permits: Arc::new(Semaphore::new(limits.max_concurrent)),
            limits,
            budget,
            spent: AtomicU64::new(0),
            paused,
            cancel: CancellationToken::new(),
            state: Mutex::new(State::default()),
            events: Mutex::new(vec![]),
            sink: None,
            failure: Mutex::new(None),
            pause_changes: Mutex::new(()),
            reuse: Mutex::new(None),
            controls: Mutex::new(BTreeMap::new()),
        })
    }

    #[must_use]
    pub fn with_sink(mut self, sink: Arc<dyn EventSink>) -> Self {
        self.sink = Some(sink);
        self
    }

    /// # Errors
    /// Reports poisoned scheduler state; callers must configure reuse before running.
    pub fn with_reuse(self, policy: ReusePolicy) -> Result<Self, String> {
        self.spent.store(policy.spent(), Ordering::SeqCst);
        self.state
            .lock()
            .map_err(|_| "scheduler lock poisoned")?
            .next_id = policy.next_agent_id();
        *self.reuse.lock().map_err(|_| "reuse lock poisoned")? = Some(policy);
        Ok(self)
    }

    pub fn pause(&self) {
        self.set_paused(true);
    }
    pub fn continue_run(&self) {
        self.set_paused(false);
    }
    fn set_paused(&self, paused: bool) {
        let Ok(_change) = self.pause_changes.lock() else {
            self.fail("pause lock poisoned".into());
            return;
        };
        if self.record(RunEvent::Paused { paused }).is_ok() {
            self.paused.send_replace(paused);
        }
    }
    #[must_use]
    pub fn is_paused(&self) -> bool {
        *self.paused.borrow()
    }
    /// # Errors
    /// Reports an inactive agent or unavailable scheduler state.
    pub fn stop_agent(&self, id: &str) -> Result<(), String> {
        self.direct_agent(id, AgentDirective::Stop)
    }
    /// # Errors
    /// Reports an inactive agent or unavailable scheduler state.
    pub fn restart_agent(&self, id: &str) -> Result<(), String> {
        self.direct_agent(id, AgentDirective::Restart)
    }
    fn direct_agent(&self, id: &str, directive: AgentDirective) -> Result<(), String> {
        let controls = self
            .controls
            .lock()
            .map_err(|_| "agent control lock poisoned")?;
        let sender = controls
            .get(id)
            .ok_or_else(|| format!("agent is not active: {id}"))?;
        sender.send_replace(directive);
        Ok(())
    }
    pub fn stop(&self) {
        self.cancel.cancel();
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

    fn observe(&self, id: &str, event: AgentEvent) -> Result<(), String> {
        if let AgentEvent::Tokens { input, output } = &event {
            let total = input.saturating_add(*output);
            let previous = self
                .spent
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |previous| {
                    Some(previous.saturating_add(total))
                })
                .map_err(|_| "token accounting failed")?;
            if self
                .budget
                .is_some_and(|limit| previous < limit && previous.saturating_add(total) >= limit)
            {
                self.record(RunEvent::Limit { message: "token budget reached; no new agents will start, active agents can overshoot".into() })?;
            }
        }
        self.record(RunEvent::AgentUpdate {
            id: id.into(),
            event,
        })
    }

    async fn attempt(
        &self,
        id: &str,
        spec: AgentSpec,
        directive: &mut watch::Receiver<AgentDirective>,
    ) -> Result<Attempt, String> {
        match *directive.borrow_and_update() {
            AgentDirective::Stop => return Ok(Attempt::Outcome(AgentOutcome::Stopped)),
            AgentDirective::Restart | AgentDirective::None => {}
        }
        let stall =
            Duration::from_millis(spec.stall_ms.unwrap_or(self.limits.default_agent_stall_ms));
        let cancel = self.cancel.child_token();
        let _guard = cancel.clone().drop_guard();
        let (tx, mut rx) = mpsc::channel(64);
        let mut future = self.backend.run(spec, tx, cancel.clone());
        let timeout = tokio::time::sleep(stall);
        tokio::pin!(timeout);
        let mut receiving = true;
        let interrupted = loop {
            tokio::select! {
                biased;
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
                        if let Err(error) = self.observe(id,event) { break Err(error); }
                        let Some(deadline) = tokio::time::Instant::now().checked_add(stall) else { break Err("stall deadline exceeds the clock range".into()); };
                        timeout.as_mut().reset(deadline);
                    },
                    None=>receiving=false,
                },
                outcome=&mut future=>{
                    while let Ok(event)=rx.try_recv(){self.observe(id,event)?;}
                    return Ok(Attempt::Outcome(outcome));
                },
                ()=&mut timeout=>break Ok(Attempt::Outcome(AgentOutcome::Failed{reason:"agent inactivity timeout".into(),retryable:true})),
            }
        };
        cancel.cancel();
        let mut persist_error = None;
        let cleanup = async {
            loop {
                tokio::select! {
                    event = rx.recv(), if receiving => match event {
                        Some(event) => if let Err(error) = self.observe(id, event) { persist_error.get_or_insert(error); },
                        None => receiving = false,
                    },
                    _ = &mut future => break,
                }
            }
        };
        let cleaned = tokio::time::timeout(Duration::from_secs(5), cleanup)
            .await
            .is_ok();
        rx.close();
        while let Ok(event) = rx.try_recv() {
            if let Err(error) = self.observe(id, event) {
                persist_error.get_or_insert(error);
            }
        }
        if let Some(error) = persist_error {
            return Err(error);
        }
        let status = interrupted?;
        if !cleaned {
            self.record(RunEvent::Limit {
                message: format!("{id}: backend cleanup exceeded five seconds"),
            })?;
            return Ok(Attempt::Outcome(AgentOutcome::Failed {
                reason: "backend did not finish cleanup before the deadline".into(),
                retryable: false,
            }));
        }
        Ok(status)
    }

    fn reserve(&self, spec: &AgentSpec) -> Result<Reservation, String> {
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
        let base = agent_key(spec, 0);
        let occurrence = state.occurrences.get(&base).copied().unwrap_or_default();
        let key = agent_key(spec, occurrence);
        let mut reuse = self.reuse.lock().map_err(|_| "reuse lock poisoned")?;
        let cached = reuse
            .as_ref()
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
    ) -> Result<AgentOutcome, String> {
        let (control, mut directive) = watch::channel(AgentDirective::None);
        self.controls
            .lock()
            .map_err(|_| "agent control lock poisoned")?
            .insert(id.into(), control);
        let _lease = ControlLease {
            id,
            controls: &self.controls,
        };
        let original_prompt = spec.prompt.clone();
        let mut retryable_failures = 0_u32;
        let mut schema_failures = 0_u32;
        let mut attempt = 1;
        let mut retry_reason = None;
        Ok(loop {
            if !self.unpaused().await || *directive.borrow() == AgentDirective::Stop {
                break AgentOutcome::Stopped;
            }
            if let Some(outcome) = self.exhausted_attempt()? {
                break outcome;
            }
            if let Some(reason) = retry_reason.take() {
                attempt += 1;
                self.record(RunEvent::Retry {
                    id: id.into(),
                    attempt,
                    reason,
                })?;
            }
            let outcome = match self.attempt(id, spec.clone(), &mut directive).await? {
                Attempt::Outcome(outcome) => outcome,
                Attempt::Restart => {
                    retry_reason = Some("restart requested by user".into());
                    continue;
                }
            };
            let reason = match outcome {
                AgentOutcome::Completed {
                    text,
                    value,
                    worktree,
                } => {
                    match validator
                        .map(|validator| validate_output(validator, &text, value))
                        .transpose()
                    {
                        Ok(value) => {
                            break AgentOutcome::Completed {
                                text,
                                value,
                                worktree,
                            };
                        }
                        Err(error) => {
                            let reason = format!("JSON validation failed: {error}");
                            if schema_failures >= 3 {
                                break AgentOutcome::Failed {
                                    reason,
                                    retryable: false,
                                };
                            }
                            schema_failures += 1;
                            spec.prompt = format!(
                                "{original_prompt}\n{reason}\nReturn a JSON result matching the requested schema."
                            );
                            reason
                        }
                    }
                }
                AgentOutcome::Failed {
                    reason,
                    retryable: true,
                } if retryable_failures < 2 => {
                    retryable_failures += 1;
                    if self.budget_exhausted() {
                        reason
                    } else {
                        match self
                            .retry_delay(
                                &mut directive,
                                Duration::from_secs(1 << (retryable_failures - 1)),
                            )
                            .await?
                        {
                            AgentDirective::None => reason,
                            AgentDirective::Stop => break AgentOutcome::Stopped,
                            AgentDirective::Restart => "restart requested by user".into(),
                        }
                    }
                }
                other => break other,
            };
            retry_reason = Some(reason);
        })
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

    fn outcome_value(outcome: &AgentOutcome) -> Value {
        match outcome {
            AgentOutcome::Completed {
                text,
                value,
                worktree,
            } => {
                let result = value.clone().unwrap_or_else(|| Value::String(text.clone()));
                if let Some(worktree) = worktree {
                    let mut wrapper = serde_json::Map::new();
                    wrapper.insert("result".into(), result);
                    wrapper.insert(
                        "worktree".into(),
                        serde_json::json!({"path": worktree.path, "branch": worktree.branch, "changed": worktree.changed}),
                    );
                    Value::Object(wrapper)
                } else {
                    result
                }
            }
            _ => Value::Null,
        }
    }

    async fn agent(&self, mut spec: AgentSpec) -> Result<Value, String> {
        crate::runtime::validate_stall_ms(spec.stall_ms)?;
        if self.cancel.is_cancelled() {
            return Ok(Value::Null);
        }
        let validator = spec
            .schema
            .as_ref()
            .map(|schema| {
                validate_local_references(schema)?;
                jsonschema::JSONSchema::options()
                    .with_resolver(NoExternalSchemas)
                    .compile(schema)
                    .map_err(|error| format!("invalid schema: {error}"))
            })
            .transpose()?;
        if spec.phase.is_none() {
            spec.phase.clone_from(
                &self
                    .state
                    .lock()
                    .map_err(|_| "scheduler lock poisoned")?
                    .phase,
            );
        }
        let permit = loop {
            if !self.unpaused().await {
                return Ok(Value::Null);
            }
            let acquired = tokio::select! {()=self.cancel.cancelled()=>return Ok(Value::Null),permit=self.permits.clone().acquire_owned()=>permit.map_err(|error|error.to_string())?};
            if !*self.paused.borrow() {
                break acquired;
            }
        };
        let _permit = permit;
        let (id, key) = match self.reserve(&spec)? {
            Reservation::Stopped => return Ok(Value::Null),
            Reservation::Reused { id, key, outcome } => {
                let value = Self::outcome_value(&outcome);
                self.record(RunEvent::AgentReused { id, key, outcome })?;
                return Ok(value);
            }
            Reservation::Started { id, key } => (id, key),
        };
        spec.agent_id = Some(id.clone());
        self.record(RunEvent::AgentStarted {
            id: id.clone(),
            key,
            spec: Box::new(spec.clone()),
            attempt: 1,
            defaults: self.defaults.clone(),
        })?;
        let final_outcome = self.run_attempts(&id, spec, validator.as_ref()).await?;
        let value = Self::outcome_value(&final_outcome);
        self.record(RunEvent::AgentFinished {
            id,
            outcome: final_outcome,
        })?;
        Ok(value)
    }
}

impl EngineHost for Scheduler {
    fn resolve_agent(&self, request: AgentRequest) -> Result<AgentSpec, String> {
        Self::resolve_agent(self, request)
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
            let spec = self.resolve_agent(request)?;
            self.agent(spec).await
        })
    }
    fn start_resolved_agent(
        &self,
        spec: AgentSpec,
    ) -> Pin<Box<dyn Future<Output = Result<Value, String>> + Send + '_>> {
        Box::pin(self.agent(spec))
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
        self.spent.load(Ordering::SeqCst)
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
