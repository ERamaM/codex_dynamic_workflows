//! Process-independent concurrency, cancellation, retries, schema and token limits.
use crate::EngineHost;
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

pub trait EventSink: Send + Sync {
    /// # Errors
    /// Returns a persistence error; the scheduler must fail rather than lose events.
    fn emit(&self, event: &RunEvent) -> Result<(), String>;
}

#[derive(Debug, Default)]
struct State {
    count: usize,
    occurrences: BTreeMap<AgentKey, u32>,
    phase: Option<String>,
}

pub struct Scheduler {
    backend: Arc<dyn AgentBackend>,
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
impl jsonschema::Retrieve for NoExternalSchemas {
    fn retrieve(
        &self,
        uri: &jsonschema::Uri<String>,
    ) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        Err(format!("external schema retrieval is unavailable: {uri}").into())
    }
}

impl Scheduler {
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
        })
    }

    #[must_use]
    pub fn with_sink(mut self, sink: Arc<dyn EventSink>) -> Self {
        self.sink = Some(sink);
        self
    }

    pub fn pause(&self) {
        self.paused.send_replace(true);
    }
    pub fn continue_run(&self) {
        self.paused.send_replace(false);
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
            let _ = self
                .spent
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |previous| {
                    Some(previous.saturating_add(total))
                });
        }
        self.record(RunEvent::AgentUpdate {
            id: id.into(),
            event,
        })
    }

    async fn attempt(&self, id: &str, spec: AgentSpec) -> Result<AgentOutcome, String> {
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
                ()=self.cancel.cancelled()=>return Ok(AgentOutcome::Stopped),
                event=rx.recv(),if receiving=>match event {
                    Some(event)=>{self.observe(id,event)?;timeout.as_mut().reset(tokio::time::Instant::now()+stall);},
                    None=>receiving=false,
                },
                outcome=&mut future=>{
                    while let Ok(event)=rx.try_recv(){self.observe(id,event)?;}
                    return Ok(outcome);
                },
                ()=&mut timeout=>return Ok(AgentOutcome::Failed{reason:"agent inactivity timeout".into(),retryable:true}),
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
        Ok((format!("agent-{}", state.count), key))
    }

    async fn run_attempts(
        &self,
        id: &str,
        mut spec: AgentSpec,
        validator: Option<&jsonschema::Validator>,
    ) -> Result<AgentOutcome, String> {
        let original_prompt = spec.prompt.clone();
        let mut retryable_failures = 0_u32;
        let mut schema_failures = 0_u32;
        let mut attempt = 1;
        Ok(loop {
            if !self.unpaused().await {
                break AgentOutcome::Stopped;
            }
            let outcome = self.attempt(id, spec.clone()).await?;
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
                            validator
                                .validate(&value)
                                .map(|()| value.clone())
                                .map_err(|error| error.to_string())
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

    async fn agent(&self, mut spec: AgentSpec) -> Result<Value, String> {
        if self.cancel.is_cancelled() {
            return Ok(Value::Null);
        }
        let validator = spec
            .schema
            .as_ref()
            .map(|schema| {
                jsonschema::options()
                    .with_retriever(NoExternalSchemas)
                    .build(schema)
                    .map_err(|error| format!("invalid schema: {error}"))
            })
            .transpose()?;
        if self.budget.is_some_and(|total| self.spent() >= total) {
            self.record(RunEvent::Limit {
                message: "token budget exhausted".into(),
            })?;
            return Err("token budget exhausted".into());
        }
        let (id, key) = self.reserve(&mut spec)?;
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
            spec: spec.clone(),
            attempt: 1,
        })?;
        let final_outcome = self.run_attempts(&id, spec, validator.as_ref()).await?;
        let value = match &final_outcome {
            AgentOutcome::Completed {
                text,
                value,
                worktree,
            } => {
                let result = value.clone().unwrap_or_else(|| Value::String(text.clone()));
                if let Some(worktree) = worktree {
                    serde_json::json!({"result":result,"worktree":worktree})
                } else {
                    result
                }
            }
            _ => Value::Null,
        };
        self.record(RunEvent::AgentFinished {
            id,
            outcome: final_outcome,
        })?;
        Ok(value)
    }
}

impl EngineHost for Scheduler {
    fn start_agent(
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
