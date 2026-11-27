//! One-level child workflows with independent JavaScript runtimes.
use crate::{AgentRequest, EngineHost, ParsedScript, RunInput};
use serde_json::Value;
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use tokio::sync::Semaphore;
use wf_core::{AgentSpec, SandboxMode};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum WorkflowRef {
    Name(String),
    Path(String),
}

#[derive(Debug, Clone)]
pub struct LoadedChild {
    pub parsed: ParsedScript,
    pub digest: String,
    pub source: String,
}
pub trait WorkflowSource: Send + Sync {
    /// # Errors
    /// Rejects missing, invalid, linked or out-of-scope sources.
    fn load(&self, reference: &WorkflowRef) -> Result<LoadedChild, String>;
}
pub(crate) struct ChildRuntime {
    permits: Arc<Semaphore>,
    waiting_announced: AtomicBool,
    script_messages: AtomicUsize,
}
impl Default for ChildRuntime {
    fn default() -> Self {
        Self {
            permits: Arc::new(Semaphore::new(8)),
            waiting_announced: AtomicBool::new(false),
            script_messages: AtomicUsize::new(0),
        }
    }
}
impl ChildRuntime {
    pub(crate) fn message(&self, host: &dyn EngineHost, emit: impl FnOnce()) {
        const MAX: usize = 10_000;
        let count =
            self.script_messages
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                    (count <= MAX).then_some(count + 1)
                });
        match count {
            Ok(MAX) => {
                host.limit("script message limit of 10000 reached; further messages omitted");
            }
            Ok(_) => emit(),
            Err(_) => {}
        }
    }
}
pub(crate) fn reference(value: Value) -> Result<WorkflowRef, String> {
    match value {
        Value::String(name) => Ok(WorkflowRef::Name(name)),
        Value::Object(object) if object.len() == 1 => object
            .get("scriptPath")
            .and_then(Value::as_str)
            .map(|path| WorkflowRef::Path(path.into()))
            .ok_or_else(|| "workflow reference requires a string scriptPath".into()),
        _ => Err("workflow requires a name or {scriptPath}".into()),
    }
}

struct ChildHost {
    parent: Arc<dyn EngineHost>,
    name: String,
    phase: Mutex<Option<String>>,
    ceiling: SandboxMode,
}
impl ChildHost {
    fn prepare(&self, request: AgentRequest) -> Result<AgentSpec, String> {
        let mut spec = self.parent.resolve_agent(request)?;
        if self.ceiling == SandboxMode::ReadOnly
            && (spec.sandbox == SandboxMode::WorkspaceWrite || spec.isolation.is_some())
        {
            return Err("agent exceeds child meta.sandbox".into());
        }
        let phase = spec.phase.clone().or(self
            .phase
            .lock()
            .map_err(|_| "child phase lock poisoned")?
            .clone());
        spec.phase = Some(phase.map_or_else(
            || format!("▸ {}", self.name),
            |phase| format!("▸ {} · {phase}", self.name),
        ));
        Ok(spec)
    }
}
impl EngineHost for ChildHost {
    fn repo_read(&self, request: crate::RepoRequest) -> crate::runtime::HostReadFuture<'_> {
        self.parent.repo_read(request)
    }

    fn start_agent(
        &self,
        request: AgentRequest,
    ) -> Pin<Box<dyn Future<Output = Result<Value, String>> + Send + '_>> {
        Box::pin(async move {
            self.parent
                .start_resolved_agent(self.prepare(request)?)
                .await
        })
    }
    fn start_report(
        &self,
        request: AgentRequest,
        scope: tokio_util::sync::CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<crate::AgentReport, crate::HostError>> + Send + '_>>
    {
        Box::pin(async move {
            let spec = self.prepare(request).map_err(crate::HostError::Catchable)?;
            self.parent.start_resolved_report(spec, scope).await
        })
    }

    fn fatal(&self, message: &str) {
        self.parent.fatal(message);
    }
    fn phase(&self, title: &str) {
        if let Ok(mut phase) = self.phase.lock() {
            *phase = Some(title.into());
        }
    }
    fn log(&self, message: &str) {
        self.parent.log(message);
    }
    fn spent(&self) -> u64 {
        self.parent.spent()
    }
    fn limit(&self, message: &str) {
        self.parent.limit(message);
    }
    fn stopped(&self) -> bool {
        self.parent.stopped()
    }
    fn failure(&self) -> Option<String> {
        self.parent.failure()
    }
}

pub(crate) async fn run(
    reference: WorkflowRef,
    args: Value,
    mut input: RunInput,
    parent: Arc<dyn EngineHost>,
    depth: usize,
    children: Arc<ChildRuntime>,
) -> Result<Value, String> {
    if depth != 0 {
        return Err("nested workflows are limited to one level".into());
    }
    if parent.stopped() {
        return Err("workflow stopped".into());
    }
    let permit = if let Ok(permit) = children.permits.clone().try_acquire_owned() {
        permit
    } else {
        if !children.waiting_announced.swap(true, Ordering::Relaxed) {
            parent.limit("child concurrency limit 8 reached; remaining children wait");
        }
        children
            .permits
            .clone()
            .acquire_owned()
            .await
            .map_err(|e| e.to_string())?
    };
    let _permit = permit;
    if parent.stopped() {
        return Err("workflow stopped".into());
    }
    let loaded = parent.load_workflow(&reference)?;
    if input.script.meta.sandbox == SandboxMode::ReadOnly
        && loaded.parsed.meta.sandbox == SandboxMode::WorkspaceWrite
    {
        return Err("child exceeds approved parent meta.sandbox".into());
    }
    let name = loaded.parsed.meta.name.clone();
    let host = Arc::new(ChildHost {
        parent: parent.clone(),
        name: name.clone(),
        phase: Mutex::new(None),
        ceiling: loaded.parsed.meta.sandbox,
    });
    input.script = loaded.parsed;
    input.args = args;
    let value = Box::pin(crate::runtime::execute(
        input,
        host,
        depth + 1,
        children.clone(),
    ))
    .await?;
    if parent.stopped() {
        return Err("workflow stopped".into());
    }
    let json = value.to_string();
    let end = json.floor_char_boundary(json.len().min(4096));
    children.message(parent.as_ref(), || {
        if end < json.len() {
            parent.limit("child result log truncated at 4 KiB; returned JSON remains complete");
        }
        parent.log(&format!(
            "workflow {name} [{}; {}] => {}{}",
            loaded.source,
            loaded.digest,
            &json[..end],
            if end < json.len() { " [truncated]" } else { "" }
        ));
    });
    Ok(value)
}

#[cfg(test)]
mod tests {
    use rquickjs::{AsyncContext, AsyncRuntime, Function, Promise, prelude::Async};

    #[tokio::test]
    async fn child_runtime_runs_nested_in_parent() -> Result<(), Box<dyn std::error::Error>> {
        let runtime = AsyncRuntime::new()?;
        let context = AsyncContext::full(&runtime).await?;
        let value = context
            .async_with(async |ctx| {
                let child = Function::new(
                    ctx.clone(),
                    Async(|| async {
                        let runtime = AsyncRuntime::new()?;
                        let context = AsyncContext::full(&runtime).await?;
                        context
                            .async_with(async |ctx| ctx.eval::<i32, _>("21*2"))
                            .await
                    }),
                )?;
                ctx.globals().set("child", child)?;
                let promise: Promise = ctx.eval("(async()=>await child())()")?;
                promise.into_future::<i32>().await
            })
            .await?;
        assert_eq!(value, 42);
        Ok(())
    }
}
