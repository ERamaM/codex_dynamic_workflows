//! Memory-bounded `QuickJS` execution with a process-independent host API.

use crate::{AgentReport, EngineSession, HostError, ParsedScript};
use rquickjs::{AsyncContext, AsyncRuntime, CaughtError, Function, Promise, prelude::Async};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    future::{Future, poll_fn},
    pin::{Pin, pin},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
use wf_core::{AgentSpec, Limits, RunStatus, SandboxMode, ScriptAgentOptions};

#[derive(Debug, Clone)]
pub struct AgentRequest {
    pub spec: AgentSpec,
    pub sandbox_explicit: bool,
}

/// Host-trusted team lease context bound to one running agent invocation.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TeamContext {
    pub(crate) actor: String,
    pub(crate) task_id: String,
    pub(crate) fence: u64,
}
impl From<AgentSpec> for AgentRequest {
    fn from(spec: AgentSpec) -> Self {
        Self {
            spec,
            sandbox_explicit: true,
        }
    }
}

pub type HostReadFuture<'a> = Pin<Box<dyn Future<Output = Result<Value, HostError>> + Send + 'a>>;

pub trait EngineHost: Send + Sync {
    /// Resolve host-owned roles before applying a child sandbox ceiling.
    /// # Errors
    /// Reports invalid role definitions or requests.
    fn resolve_agent(&self, request: AgentRequest) -> Result<AgentSpec, String> {
        Ok(request.spec)
    }
    /// # Errors
    /// Unsupported or missing child sources are catchable workflow errors.
    fn load_workflow(&self, _reference: &crate::WorkflowRef) -> Result<crate::LoadedChild, String> {
        Err("workflow source unavailable".into())
    }
    fn resolve_agent_async(
        &self,
        request: AgentRequest,
    ) -> Pin<Box<dyn Future<Output = Result<AgentSpec, String>> + Send + '_>> {
        Box::pin(async move { self.resolve_agent(request) })
    }

    fn load_workflow_async(
        &self,
        reference: crate::WorkflowRef,
    ) -> Pin<Box<dyn Future<Output = Result<crate::LoadedChild, String>> + Send + '_>> {
        Box::pin(async move { self.load_workflow(&reference) })
    }

    fn start_agent(
        &self,
        request: AgentRequest,
    ) -> Pin<Box<dyn Future<Output = Result<Value, String>> + Send + '_>>;
    /// Dispatch a spec previously resolved by this host and checked against the child ceiling.
    fn start_resolved_agent(
        &self,
        spec: AgentSpec,
    ) -> Pin<Box<dyn Future<Output = Result<Value, String>> + Send + '_>> {
        self.start_agent(spec.into())
    }
    /// Dispatch an invocation with a group cancellation scope and a structured result.
    fn start_report(
        &self,
        request: AgentRequest,
        scope: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<AgentReport, HostError>> + Send + '_>> {
        Box::pin(async move {
            tokio::select! {
                biased;
                () = scope.cancelled() => Ok(AgentReport::stopped()),
                result = self.start_agent(request) => result.map(AgentReport::legacy).map_err(HostError::Catchable),
            }
        })
    }

    fn start_resolved_report(
        &self,
        spec: AgentSpec,
        scope: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<AgentReport, HostError>> + Send + '_>> {
        self.start_report(spec.into(), scope)
    }

    /// Dispatch an agent invocation carrying a host-trusted team lease context.
    fn start_team_report(
        &self,
        request: AgentRequest,
        scope: CancellationToken,
        _context: TeamContext,
    ) -> Pin<Box<dyn Future<Output = Result<AgentReport, HostError>> + Send + '_>> {
        self.start_report(request, scope)
    }

    fn open_session(
        self: Arc<Self>,
        _request: AgentRequest,
    ) -> wf_core::BackendFuture<'static, Result<Arc<dyn EngineSession>, HostError>> {
        Box::pin(async {
            Err(HostError::Catchable(
                "agent sessions are unavailable".into(),
            ))
        })
    }

    fn open_resolved_session(
        self: Arc<Self>,
        spec: AgentSpec,
    ) -> wf_core::BackendFuture<'static, Result<Arc<dyn EngineSession>, HostError>> {
        self.open_session(spec.into())
    }

    fn repo_read(&self, _request: crate::RepoRequest) -> HostReadFuture<'_> {
        Box::pin(async { Err(HostError::Catchable("repo provider unavailable".into())) })
    }

    /// Apply a host-bound team board request for this run.
    fn team_request(&self, _actor: String, _request: Value) -> HostReadFuture<'_> {
        Box::pin(async { Err(HostError::Catchable("team service unavailable".into())) })
    }

    /// # Errors
    /// Native hosts report unsuccessful persistence of the child lifecycle.
    fn child_event(&self, _event: wf_core::RunEvent) -> wf_core::PersistFuture<'_> {
        Box::pin(async { Ok(()) })
    }

    /// Persist a private, hash-only control audit record through the host.
    fn control_audit(&self, _audit: wf_core::ControlAudit) -> wf_core::PersistFuture<'_> {
        Box::pin(async { Ok(()) })
    }
    fn fatal(&self, _message: &str) {}
    fn phase(&self, title: &str);
    fn log(&self, message: &str);
    fn spent(&self) -> u64;
    fn usage(&self) -> Value {
        wf_core::TokenUsage::from_counts(0, self.spent()).breakdown()
    }
    fn limit(&self, message: &str) {
        self.log(message);
    }
    fn workflow_stop_token(&self) -> CancellationToken {
        CancellationToken::new()
    }
    fn stopped(&self) -> bool {
        false
    }
    fn failure(&self) -> Option<String> {
        None
    }
}

#[derive(Debug, Clone)]
pub struct RunInput {
    pub root_identity: Option<crate::children::WorkflowIdentity>,
    pub script: ParsedScript,
    pub args: Value,
    pub budget_total: Option<u64>,
    pub limits: Limits,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunOutput {
    pub result: Value,
    pub status: RunStatus,
}

pub(crate) fn host_error(error: impl Into<String>) -> rquickjs::Error {
    rquickjs::Error::new_from_js_message("workflow", "host", error.into())
}

const HOST_ERROR_LIMIT: usize = 256;
const HOST_ERROR_MESSAGE: &str = "script exceeded 256 consecutive host errors";

#[derive(Default)]
struct ScriptClock {
    active: Option<Instant>,
    elapsed: Duration,
}

impl ScriptClock {
    fn start(&mut self) {
        self.active = Some(Instant::now());
    }

    fn pause(&mut self) {
        if let Some(started) = self.active.take() {
            self.elapsed += started.elapsed();
        }
    }

    fn expired(&self, limit: Duration) -> bool {
        self.elapsed
            + self
                .active
                .map_or(Duration::ZERO, |started| started.elapsed())
            > limit
    }
}

async fn metered<F: Future>(clock: &Mutex<ScriptClock>, future: F, active: bool) -> F::Output {
    let mut future = pin!(future);
    poll_fn(|cx| {
        if let Ok(mut clock) = clock.lock() {
            if active {
                clock.start();
            } else {
                clock.pause();
            }
        }
        let result = future.as_mut().poll(cx);
        if let Ok(mut clock) = clock.lock() {
            if active {
                clock.pause();
            } else {
                clock.start();
            }
        }
        result
    })
    .await
}

pub(crate) async fn host_call(
    errors: &AtomicUsize,
    call: impl Future<Output = rquickjs::Result<(Value, bool)>>,
) -> rquickjs::Result<String> {
    if errors.load(Ordering::Relaxed) >= HOST_ERROR_LIMIT {
        return Err(host_error(HOST_ERROR_MESSAGE));
    }
    let result = call.await.and_then(|(value, completed)| {
        serde_json::to_string(&value)
            .map(|encoded| (encoded, completed))
            .map_err(|error| host_error(error.to_string()))
    });
    if matches!(result, Ok((_, true))) {
        // Once exhausted, the ceiling is terminal even if a queued operation succeeds.
        let _ = errors.try_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
            (count < HOST_ERROR_LIMIT).then_some(0)
        });
    } else {
        errors.fetch_add(1, Ordering::Relaxed);
    }
    result.map(|(encoded, _)| encoded)
}

fn truncate(value: String, max: usize) -> String {
    const SUFFIX: &str = " [truncated]";
    if value.len() <= max {
        return value;
    }
    let mut value = value;
    value.truncate(value.floor_char_boundary(max - SUFFIX.len()));
    value.push_str(SUFFIX);
    value
}

pub(crate) fn validate_stall_ms(value: Option<u64>) -> Result<(), String> {
    if value.is_some_and(|value| !(1_000..=86_400_000).contains(&value)) {
        return Err("stallMs must be between 1000 and 86400000 milliseconds".into());
    }
    Ok(())
}

pub(crate) fn validate_timeout_ms(value: Option<u64>) -> Result<(), String> {
    if value.is_some_and(|value| !(1_000..=86_400_000).contains(&value)) {
        return Err("timeoutMs must be between 1000 and 86400000 milliseconds".into());
    }
    Ok(())
}

pub(crate) fn script_request(encoded: &str, ceiling: SandboxMode) -> Result<AgentRequest, String> {
    let options: ScriptAgentOptions =
        serde_json::from_str(encoded).map_err(|error| error.to_string())?;
    validate_stall_ms(options.stall_ms)?;
    validate_timeout_ms(options.timeout_ms)?;
    let sandbox_explicit = options.sandbox.is_some();
    let spec = AgentSpec::from(options);
    if (spec.sandbox == SandboxMode::WorkspaceWrite || spec.isolation.is_some())
        && ceiling != SandboxMode::WorkspaceWrite
    {
        return Err("agent exceeds approved meta.sandbox".into());
    }
    Ok(AgentRequest {
        spec,
        sandbox_explicit,
    })
}
pub(crate) fn fatal_host_error(
    host: &dyn EngineHost,
    fatal: &Mutex<Option<String>>,
    error: String,
) -> rquickjs::Error {
    if let Ok(mut fault) = fatal.lock() {
        *fault = Some(error.clone());
    }
    host.fatal(&error);
    host_error(error)
}

fn bind_repo(
    ctx: &rquickjs::Ctx<'_>,
    host: Arc<dyn EngineHost>,
    errors: Arc<AtomicUsize>,
    fatal: Arc<Mutex<Option<String>>>,
) -> rquickjs::Result<()> {
    let function = Function::new(
        ctx.clone(),
        Async(move |encoded: String| {
            let host = host.clone();
            let errors = errors.clone();
            let fatal = fatal.clone();
            async move {
                host_call(&errors, async move {
                    let request = crate::RepoRequest::parse(&encoded).map_err(host_error)?;
                    match host.repo_read(request).await {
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
    ctx.globals().set("__wfRepo", function)
}

fn bind_team(
    ctx: &rquickjs::Ctx<'_>,
    host: Arc<dyn EngineHost>,
    errors: Arc<AtomicUsize>,
    fatal: Arc<Mutex<Option<String>>>,
) -> rquickjs::Result<()> {
    let function = Function::new(
        ctx.clone(),
        Async(move |actor: String, encoded: String| {
            let host = host.clone();
            let errors = errors.clone();
            let fatal = fatal.clone();
            async move {
                host_call(&errors, async move {
                    let (actor, request) =
                        crate::team_host::parse_call(actor, &encoded).map_err(host_error)?;
                    match host.team_request(actor, request).await {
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
    ctx.globals().set("__wfTeam", function)
}

fn bind_agent(
    ctx: &rquickjs::Ctx<'_>,
    host: Arc<dyn EngineHost>,
    ceiling: SandboxMode,
    scopes: Arc<crate::race::RaceScopes>,
    errors: Arc<AtomicUsize>,
    fatal: Arc<Mutex<Option<String>>>,
    sessions: Arc<crate::sessions::Registry>,
) -> rquickjs::Result<()> {
    crate::sessions::bind(
        ctx,
        host.clone(),
        ceiling,
        scopes.clone(),
        errors.clone(),
        fatal.clone(),
        sessions,
    )?;
    let agent = Function::new(
        ctx.clone(),
        Async(
            move |encoded: String, structured: bool, group: u32, team: String| {
                let host = host.clone();
                let errors = errors.clone();
                let fatal = fatal.clone();
                let scope = scopes.enter(group);
                async move {
                    host_call(&errors, async move {
                        let scope = scope.map_err(host_error)?;
                        let team = if team.is_empty() {
                            Ok(None)
                        } else {
                            serde_json::from_str::<TeamContext>(&team)
                                .map(Some)
                                .map_err(|error| error.to_string())
                        };
                        let result = match (script_request(&encoded, ceiling), team) {
                            (Ok(request), Ok(Some(context))) => {
                                host.start_team_report(request, scope.token(), context)
                                    .await
                            }
                            (Ok(request), Ok(None)) => {
                                host.start_report(request, scope.token()).await
                            }
                            (Err(error), _) => Err(HostError::Catchable(error)),
                            (_, Err(error)) => Err(HostError::Catchable(format!(
                                "invalid team context: {error}"
                            ))),
                        };
                        if scope.cancelled() && !matches!(result, Err(HostError::Fatal(_))) {
                            return Err(host_error("race branch cancelled"));
                        }
                        match result {
                            Ok(report) if structured => Ok((report.into_json(), true)),
                            Ok(report) => Ok((report.into_legacy(), true)),
                            Err(HostError::Catchable(error)) if structured => {
                                Ok((AgentReport::catchable(error).into_json(), false))
                            }
                            Err(HostError::Catchable(error)) => Err(host_error(error)),
                            Err(HostError::Fatal(error)) => {
                                Err(fatal_host_error(host.as_ref(), &fatal, error))
                            }
                        }
                    })
                    .await
                }
            },
        ),
    )?;
    ctx.globals().set("__wfAgent", agent)
}

pub(crate) async fn execute(
    input: RunInput,
    host: Arc<dyn EngineHost>,
    ancestry: Vec<crate::children::ChildFrame>,
    children: Arc<crate::children::ChildRuntime>,
) -> Result<Value, String> {
    let memory_limit = crate::children::memory_limit(ancestry.len());
    if input.limits.script_memory > memory_limit && ancestry.is_empty() {
        host.limit("script memory capped at 64 MiB");
    }
    if input.limits.script_stall > std::time::Duration::from_secs(30) {
        host.limit("script stall watchdog capped at 30 seconds");
    }
    let runtime = AsyncRuntime::new().map_err(|error| error.to_string())?;
    runtime
        .set_memory_limit(input.limits.script_memory.min(memory_limit))
        .await;
    let clock = Arc::new(Mutex::new(ScriptClock::default()));
    input.script.meta.validate_args(&input.args)?;
    let errors = Arc::new(AtomicUsize::new(0));
    let fatal = Arc::new(Mutex::new(None::<String>));
    let fault = fatal.clone();
    let interrupt_clock = clock.clone();
    let interrupt_errors = errors.clone();
    let cancel_host = host.clone();
    let stall = input
        .limits
        .script_stall
        .min(std::time::Duration::from_secs(30));
    runtime
        .set_interrupt_handler(Some(Box::new(move || {
            fault.lock().map_or(true, |error| error.is_some())
                || cancel_host.stopped()
                || interrupt_errors.load(Ordering::Relaxed) >= HOST_ERROR_LIMIT
                || interrupt_clock
                    .lock()
                    .map_or(true, |clock| clock.expired(stall))
        })))
        .await;
    let context = AsyncContext::full(&runtime)
        .await
        .map_err(|error| error.to_string())?;
    let sessions = Arc::new(crate::sessions::Registry::default());
    let result = metered(
        &clock,
        context.async_with(async |ctx| {
            let convert = |error| CaughtError::from_error(&ctx, error).to_string();
            let globals = ctx.globals();
            let scopes = Arc::new(crate::race::RaceScopes::default());
            bind_race(&ctx, &scopes).map_err(convert)?;
            bind_repo(&ctx, host.clone(), errors.clone(), fatal.clone()).map_err(convert)?;
            bind_team(&ctx, host.clone(), errors.clone(), fatal.clone()).map_err(convert)?;
            bind_agent(
                &ctx,
                host.clone(),
                input.script.meta.sandbox,
                scopes.clone(),
                errors.clone(),
                fatal.clone(),
                sessions.clone(),
            )
            .map_err(convert)?;
            bind_child(
                &ctx,
                host.clone(),
                input.clone(),
                ancestry,
                children.clone(),
                clock.clone(),
                (errors.clone(), scopes),
            )
            .map_err(convert)?;
            bind_activity(&ctx, host.clone(), children).map_err(convert)?;
            bind_input(&globals, &input).map_err(convert)?;
            let result = eval_script(&ctx, &input.script).await?;
            serde_json::from_str(&result)
                .map_err(|error| format!("workflow result is not JSON: {error}"))
        }),
        true,
    )
    .await;
    drop(context);
    drop(runtime);
    let result = sessions.finish(result).await;
    if let Some(error) = fatal
        .lock()
        .map_err(|_| "workflow failure lock poisoned")?
        .take()
    {
        return Err(error);
    }
    if errors.load(Ordering::Relaxed) >= HOST_ERROR_LIMIT {
        return Err(HOST_ERROR_MESSAGE.into());
    }
    if result.is_ok() && clock.lock().map_or(true, |clock| clock.expired(stall)) {
        return Err("script interrupted by the stall watchdog".into());
    }
    result
}

fn bind_input(globals: &rquickjs::Object<'_>, input: &RunInput) -> rquickjs::Result<()> {
    globals.set("__wfArgs", input.args.to_string())?;
    globals.set("__wfMaxItems", input.limits.max_items.min(4096))?;
    globals.set("__wfMaxConcurrent", input.limits.max_concurrent)?;
    globals.set(
        "__wfBudget",
        serde_json::to_string(&input.budget_total)
            .map_err(|error| host_error(error.to_string()))?,
    )
}

fn bind_child(
    ctx: &rquickjs::Ctx<'_>,
    host: Arc<dyn EngineHost>,
    input: RunInput,
    ancestry: Vec<crate::children::ChildFrame>,
    children: Arc<crate::children::ChildRuntime>,
    clock: Arc<Mutex<ScriptClock>>,
    (errors, scopes): (Arc<AtomicUsize>, Arc<crate::race::RaceScopes>),
) -> rquickjs::Result<()> {
    let child = Function::new(
        ctx.clone(),
        Async(move |reference: String, args: String, group: u32| {
            let host = host.clone();
            let input = input.clone();
            let ancestry = ancestry.clone();
            let children = children.clone();
            let clock = clock.clone();
            let errors = errors.clone();
            let scope = scopes.enter(group);
            async move {
                let scope = scope.map_err(host_error)?;
                host_call(&errors, async move {
                    let reference =
                        serde_json::from_str(&reference).map_err(|e| host_error(e.to_string()))?;
                    let reference = crate::children::reference(reference).map_err(host_error)?;
                    let args =
                        serde_json::from_str(&args).map_err(|e| host_error(e.to_string()))?;
                    // A child has a watchdog for its own VM. Charge the parent only for its own work.
                    let run = crate::children::run(
                        reference,
                        args,
                        input,
                        host,
                        ancestry,
                        children,
                        scope.token(),
                    );
                    metered(&clock, run, false)
                        .await
                        .map(|value| (value, true))
                        .map_err(host_error)
                })
                .await
            }
        }),
    )?;
    ctx.globals().set("__wfChild", child)
}

fn bind_activity(
    ctx: &rquickjs::Ctx<'_>,
    host: Arc<dyn EngineHost>,
    children: Arc<crate::children::ChildRuntime>,
) -> rquickjs::Result<()> {
    let globals = ctx.globals();
    let usage_host = host.clone();
    globals.set(
        "__wfUsage",
        Function::new(ctx.clone(), move || usage_host.usage().to_string())?,
    )?;
    let spent_host = host.clone();
    globals.set(
        "__wfSpent",
        Function::new(ctx.clone(), move || spent_host.spent())?,
    )?;
    let phase_host = host.clone();
    let phase_runtime = children.clone();
    globals.set(
        "__wfPhase",
        Function::new(ctx.clone(), move |title: String| {
            phase_runtime.message(phase_host.as_ref(), || {
                phase_host.phase(&truncate(title, 256));
            });
        })?,
    )?;
    let limit_host = host.clone();
    let limit_runtime = children.clone();
    globals.set(
        "__wfLimit",
        Function::new(ctx.clone(), move |message: String| {
            limit_runtime.limit(limit_host.as_ref(), &message);
        })?,
    )?;
    globals.set(
        "__wfLog",
        Function::new(ctx.clone(), move |message: String| {
            children.message(host.as_ref(), || host.log(&truncate(message, 8192)));
        })?,
    )
}

async fn eval_script(ctx: &rquickjs::Ctx<'_>, script: &ParsedScript) -> Result<String, String> {
    const COMPILED: &str = "workflow-compiled.js";
    let prefix = format!(
        "(async function(){{\n'use strict';\n{}\nreturn __wfEncode(await (async function(){{\n",
        include_str!("prelude.js")
    );
    let lines = u32::try_from(prefix.lines().count()).map_err(|e| e.to_string())?;
    let source = format!("{prefix}{}\n}})());\n}})()", script.body);
    let convert = |error| {
        let message = CaughtError::from_error(ctx, error).to_string();
        script.map_error(&message, lines, &format!("{COMPILED}:"))
    };
    let mut options = rquickjs::context::EvalOptions::default();
    options.filename = Some(COMPILED.into());
    let promise: Promise = ctx.eval_with_options(source, options).map_err(convert)?;
    promise.into_future().await.map_err(convert)
}

fn bind_race(
    ctx: &rquickjs::Ctx<'_>,
    scopes: &Arc<crate::race::RaceScopes>,
) -> rquickjs::Result<()> {
    let create = scopes.clone();
    ctx.globals().set(
        "__wfRaceCreate",
        Function::new(ctx.clone(), move |parent: u32| {
            create.create(parent).map_err(host_error)
        })?,
    )?;
    let cancel = scopes.clone();
    ctx.globals().set(
        "__wfRaceCancel",
        Function::new(ctx.clone(), move |group: u32| cancel.cancel(group))?,
    )?;
    let drain = scopes.clone();
    ctx.globals().set(
        "__wfRaceDrain",
        Function::new(
            ctx.clone(),
            Async(move |group: u32| {
                let drain = drain.clone();
                async move { drain.drain(group).await.map_err(host_error) }
            }),
        )?,
    )?;
    Ok(())
}
/// Run a script without ambient process, filesystem or network capabilities.
pub async fn run_workflow(input: RunInput, host: Arc<dyn EngineHost>) -> RunOutput {
    let result = execute(
        input,
        host.clone(),
        Vec::new(),
        Arc::new(crate::children::ChildRuntime::default()),
    )
    .await;
    if let Some(message) = host.failure() {
        return RunOutput {
            result: Value::Null,
            status: RunStatus::Failed { message },
        };
    }
    if host.stopped() {
        return RunOutput {
            result: Value::Null,
            status: RunStatus::Stopped,
        };
    }
    match result {
        Ok(result) => RunOutput {
            result,
            status: RunStatus::Completed,
        },
        Err(message) => RunOutput {
            result: Value::Null,
            status: RunStatus::Failed { message },
        },
    }
}
