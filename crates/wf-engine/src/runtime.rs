//! Memory-bounded `QuickJS` execution with a process-independent host API.

use crate::ParsedScript;
use rquickjs::{AsyncContext, AsyncRuntime, CaughtError, Function, Promise, prelude::Async};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Instant,
};
use wf_core::{AgentSpec, Limits, RunStatus, SandboxMode};

#[derive(Debug, Clone)]
pub struct AgentRequest {
    pub spec: AgentSpec,
    pub sandbox_explicit: bool,
}
impl From<AgentSpec> for AgentRequest {
    fn from(spec: AgentSpec) -> Self {
        Self {
            spec,
            sandbox_explicit: true,
        }
    }
}

pub trait EngineHost: Send + Sync {
    fn start_agent(
        &self,
        request: AgentRequest,
    ) -> Pin<Box<dyn Future<Output = Result<Value, String>> + Send + '_>>;
    fn phase(&self, title: &str);
    fn log(&self, message: &str);
    fn spent(&self) -> u64;
    fn limit(&self, message: &str) {
        self.log(message);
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

fn host_error(error: impl Into<String>) -> rquickjs::Error {
    rquickjs::Error::new_from_js_message("workflow", "host", error.into())
}

fn mark_progress(progress: &Mutex<Instant>) {
    if let Ok(mut clock) = progress.lock() {
        *clock = Instant::now();
    }
}

async fn execute(input: RunInput, host: Arc<dyn EngineHost>) -> Result<Value, String> {
    if input.limits.script_memory > 64 * 1024 * 1024 {
        host.limit("script memory capped at 64 MiB");
    }
    if input.limits.script_stall > std::time::Duration::from_secs(30) {
        host.limit("script stall watchdog capped at 30 seconds");
    }
    let runtime = AsyncRuntime::new().map_err(|error| error.to_string())?;
    runtime
        .set_memory_limit(input.limits.script_memory.min(64 * 1024 * 1024))
        .await;
    let progress = Arc::new(Mutex::new(Instant::now()));
    let clock = progress.clone();
    let cancel_host = host.clone();
    let stall = input
        .limits
        .script_stall
        .min(std::time::Duration::from_secs(30));
    runtime
        .set_interrupt_handler(Some(Box::new(move || {
            cancel_host.stopped() || clock.lock().map_or(true, |clock| clock.elapsed() > stall)
        })))
        .await;
    let context = AsyncContext::full(&runtime)
        .await
        .map_err(|error| error.to_string())?;
    context.async_with(async |ctx| {
        let convert = |error| CaughtError::from_error(&ctx, error).to_string();
        let globals = ctx.globals();
        let call_host = host.clone();
        let ceiling = input.script.meta.sandbox;
        let call_progress = progress.clone();
        let agent = Function::new(ctx.clone(), Async(move |encoded: String| {
            let host = call_host.clone();
            let progress = call_progress.clone();
            async move {
                let value:Value=serde_json::from_str(&encoded).map_err(|error|host_error(error.to_string()))?;
                if value.get("resolvedType").is_some() {return Err(host_error("resolvedType is reserved for the host"));}
                let sandbox_explicit=value.get("sandbox").is_some();
                let spec: AgentSpec = serde_json::from_value(value).map_err(|error| host_error(error.to_string()))?;
                if (spec.sandbox == SandboxMode::WorkspaceWrite || spec.isolation.is_some()) && ceiling != SandboxMode::WorkspaceWrite {
                    return Err(host_error("agent exceeds approved meta.sandbox"));
                }
                mark_progress(&progress);
                let result = host.start_agent(AgentRequest {spec,sandbox_explicit}).await;
                mark_progress(&progress);
                serde_json::to_string(&result.map_err(host_error)?).map_err(|error| host_error(error.to_string()))
            }
        })).map_err(convert)?;
        globals.set("__wfAgent", agent).map_err(convert)?;
        let spent_host = host.clone();
        globals.set("__wfSpent", Function::new(ctx.clone(), move || spent_host.spent()).map_err(convert)?).map_err(convert)?;
        let phase_host = host.clone();
        globals.set("__wfPhase", Function::new(ctx.clone(), move |title: String| phase_host.phase(&title)).map_err(convert)?).map_err(convert)?;
        let limit_host=host.clone();
        globals.set("__wfLimit",Function::new(ctx.clone(),move|message:String|limit_host.limit(&message)).map_err(convert)?).map_err(convert)?;
        globals.set("__wfLog", Function::new(ctx.clone(), move |message: String| host.log(&message)).map_err(convert)?).map_err(convert)?;
        globals.set("__wfArgs", input.args.to_string()).map_err(convert)?;
        globals.set("__wfBudget", serde_json::to_string(&input.budget_total).map_err(|error| error.to_string())?).map_err(convert)?;
        let source = format!("(async()=>{{\n{}\n{}\n}})().then(value=>JSON.stringify(value===undefined?null:value))", include_str!("prelude.js"), input.script.body);
        mark_progress(&progress);
        let promise: Promise = ctx.eval(source).map_err(convert)?;
        let result: String = promise.into_future().await.map_err(convert)?;
        serde_json::from_str(&result).map_err(|error| format!("workflow result is not JSON: {error}"))
    }).await
}

/// Run a script without ambient process, filesystem or network capabilities.
pub async fn run_workflow(input: RunInput, host: Arc<dyn EngineHost>) -> RunOutput {
    let result = execute(input, host.clone()).await;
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
