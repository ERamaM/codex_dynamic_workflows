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
        self.paused.send_replace(true);
        if let Err(error) = self.record(RunEvent::Paused { paused: true }) {
            self.fail(error);
        }
    }
    pub fn continue_run(&self) {
        self.paused.send_replace(false);
        if let Err(error) = self.record(RunEvent::Paused { paused: false }) {
            self.fail(error);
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
            *failure = Some(message);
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
        let stall = Duration::from_millis(spec.stall_ms.unwrap_or(600_000));
        let cancel = self.cancel.child_token();
        let _guard = cancel.clone().drop_guard();
        let (tx, mut rx) = mpsc::channel(64);
        let mut future = self.backend.run(spec, tx, cancel.clone());
        let timeout = tokio::time::sleep(stall);
        tokio::pin!(timeout);
        let mut receiving = true;
        loop {
            tokio::select! {
                biased;
                ()=self.cancel.cancelled()=>return Ok(Attempt::Outcome(AgentOutcome::Stopped)),
                changed=directive.changed()=>{
                    changed.map_err(|_|"agent control closed")?;
                    match *directive.borrow_and_update() {
                        AgentDirective::Stop=>return Ok(Attempt::Outcome(AgentOutcome::Stopped)),
                        AgentDirective::Restart=>return Ok(Attempt::Restart),
                        AgentDirective::None=>{},
                    }
                },
                event=rx.recv(),if receiving=>match event {
                    Some(event)=>{
                        self.observe(id,event)?;
                        let deadline = tokio::time::Instant::now().checked_add(stall).ok_or("stall deadline exceeds the clock range")?;
                        timeout.as_mut().reset(deadline);
                    },
                    None=>receiving=false,
                },
                outcome=&mut future=>{
                    while let Ok(event)=rx.try_recv(){self.observe(id,event)?;}
                    return Ok(Attempt::Outcome(outcome));
                },
                ()=&mut timeout=>return Ok(Attempt::Outcome(AgentOutcome::Failed{reason:"agent inactivity timeout".into(),retryable:true})),
            }
        }
    }

    fn reserve(&self, spec: &mut AgentSpec) -> Result<(String, AgentKey), String> {
        let mut state = self.state.lock().map_err(|_| "scheduler lock poisoned")?;
        if state.count >= self.limits.max_agents {
            self.record(RunEvent::Limit {
                message: format!("agent limit {} reached", self.limits.max_agents),
            })?;
            return Err("agent limit reached".into());
        }
        state.count += 1;
        if state.count == self.limits.large_warning.saturating_add(1) {
            self.record(RunEvent::Limit {
                message: format!(
                    "large workflow: more than {} agents",
                    self.limits.large_warning
                ),
            })?;
        }
        if spec.phase.is_none() {
            spec.phase.clone_from(&state.phase);
        }
        let occurrence = state.occurrences.entry(agent_key(spec, 0)).or_default();
        let key = agent_key(spec, *occurrence);
        *occurrence += 1;
        state.next_id = state
            .next_id
            .checked_add(1)
            .ok_or("agent id counter exhausted")?;
        Ok((format!("agent-{}", state.next_id), key))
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
        Ok(loop {
            if !self.unpaused().await {
                break AgentOutcome::Stopped;
            }
            let outcome = match self.attempt(id, spec.clone(), &mut directive).await? {
                Attempt::Outcome(outcome) => outcome,
                Attempt::Restart => {
                    attempt += 1;
                    self.record(RunEvent::Retry {
                        id: id.into(),
                        attempt,
                        reason: "restart requested by user".into(),
                    })?;
                    continue;
                }
            };
            let reason = match outcome {
                AgentOutcome::Completed {
                    text,
                    value,
                    worktree,
                } => {
                    if let Some(validator) = validator {
                        let parsed = value.map_or_else(
                            || serde_json::from_str(&text).map_err(|error| error.to_string()),
                            Ok,
                        );
                        match parsed.and_then(|value| {
                            validator.validate(&value).map(|()| value.clone()).map_err(
                                |mut errors| {
                                    errors.next().map_or_else(
                                        || "validation failed".into(),
                                        |error| error.to_string(),
                                    )
                                },
                            )
                        }) {
                            Ok(value) => {
                                break AgentOutcome::Completed {
                                    text,
                                    value: Some(value),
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
                    } else {
                        break AgentOutcome::Completed {
                            text,
                            value: None,
                            worktree,
                        };
                    }
                }
                AgentOutcome::Failed {
                    reason,
                    retryable: true,
                } if retryable_failures < 2 => {
                    retryable_failures += 1;
                    tokio::select! {()=self.cancel.cancelled()=>break AgentOutcome::Stopped,()=tokio::time::sleep(Duration::from_secs(1 << (retryable_failures-1)))=>{}}
                    reason
                }
                other => break other,
            };
            attempt += 1;
            self.record(RunEvent::Retry {
                id: id.to_owned(),
                attempt,
                reason,
            })?;
        })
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
        let (id, key) = self.reserve(&mut spec)?;
        spec.agent_id = Some(id.clone());
        let reused = {
            let mut reuse = self.reuse.lock().map_err(|_| "reuse lock poisoned")?;
            if let Some(policy) = reuse.as_mut() {
                match policy.decide(&key, &spec) {
                    ReuseDecision::Reuse(outcome) => Some((
                        policy.source_id(&key).ok_or("cache origin missing")?,
                        outcome,
                    )),
                    ReuseDecision::Run => None,
                }
            } else {
                None
            }
        };
        if let Some((source_id, outcome)) = reused {
            let value = Self::outcome_value(&outcome);
            self.record(RunEvent::AgentReused {
                id: source_id,
                key,
                outcome,
            })?;
            return Ok(value);
        }
        if self.budget.is_some_and(|total| self.spent() >= total) {
            self.record(RunEvent::Limit {
                message: "token budget exhausted".into(),
            })?;
            return Err("token budget exhausted".into());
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
        if self.budget.is_some_and(|total| self.spent() >= total) {
            self.record(RunEvent::Limit {
                message: "token budget exhausted".into(),
            })?;
            return Err("token budget exhausted".into());
        }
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
    fn phase(&self, title: &str) {
        if let Ok(mut state) = self.state.lock() {
            state.phase = Some(title.into());
        } else {
            self.fail("scheduler lock poisoned".into());
            return;
        }
        if let Err(error) = self.record(RunEvent::Phase {
            title: title.into(),
        }) {
            self.fail(error);
        }
    }
    fn log(&self, message: &str) {
        if let Err(error) = self.record(RunEvent::Log {
            message: message.into(),
        }) {
            self.fail(error);
        }
    }
    fn limit(&self, message: &str) {
        if let Err(error) = self.record(RunEvent::Limit {
            message: message.into(),
        }) {
            self.fail(error);
        }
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
