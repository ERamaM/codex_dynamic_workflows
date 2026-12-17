//! Nested child workflows with a shared runtime budget and ancestry.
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
use tokio_util::sync::CancellationToken;
use wf_core::{AgentSpec, RunEvent, RunStatus, SandboxMode};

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowIdentity {
    pub origin: String,
    pub digest: String,
}

impl WorkflowIdentity {
    pub(crate) fn path_label(label: &str) -> Option<&std::path::Path> {
        ["scriptPath: ", "project: ", "personal: "]
            .into_iter()
            .find_map(|prefix| label.strip_prefix(prefix))
            .map(std::path::Path::new)
    }

    fn matches(&self, loaded: &LoadedChild) -> bool {
        self.digest == loaded.digest
            && (self.origin == loaded.source
                || Self::path_label(&self.origin)
                    .zip(Self::path_label(&loaded.source))
                    .is_some_and(|(a, b)| {
                        wf_store::windows_display_path(a) == wf_store::windows_display_path(b)
                    }))
    }
}
pub trait WorkflowSource: Send + Sync {
    /// # Errors
    /// Rejects missing, invalid, linked or out-of-scope sources.
    fn load(&self, reference: &WorkflowRef) -> Result<LoadedChild, String>;
}
const CHILD_SLOTS: [usize; 4] = [8, 4, 2, 2];

pub(crate) struct ChildRuntime {
    permits: [Arc<Semaphore>; 4],
    next_id: AtomicUsize,
    waiting_announced: [AtomicBool; 4],
    script_messages: AtomicUsize,
    script_limits: AtomicUsize,
}
impl Default for ChildRuntime {
    fn default() -> Self {
        Self {
            permits: CHILD_SLOTS.map(|size| Arc::new(Semaphore::new(size))),
            next_id: AtomicUsize::new(0),
            waiting_announced: std::array::from_fn(|_| AtomicBool::new(false)),
            script_messages: AtomicUsize::new(0),
            script_limits: AtomicUsize::new(0),
        }
    }
}
impl ChildRuntime {
    pub(crate) fn limit(&self, host: &dyn EngineHost, message: &str) {
        const MAX: usize = 10_000;
        let count = self
            .script_limits
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                (count <= MAX).then_some(count + 1)
            });
        match count {
            Ok(MAX) => {
                host.limit("script limit notifications reached 10000; further notices omitted");
            }
            Ok(_) => host.limit(message),
            Err(_) => {}
        }
    }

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
// Reserve per-depth slots to keep descendants runnable when their parents await.
// 64 MiB root + 8 * 16 MiB + (4 + 2 + 2) * 8 MiB = 256 MiB maximum.
pub(crate) fn memory_limit(depth: usize) -> usize {
    (match depth {
        0 => 64,
        1 => 16,
        _ => 8,
    }) * 1024
        * 1024
}

#[derive(Clone)]
pub(crate) struct ChildFrame {
    id: String,
    name: String,
    origin: String,
    digest: String,
}

impl ChildFrame {
    fn matches(&self, source: &LoadedChild) -> bool {
        self.origin == source.source && self.digest == source.digest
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
    id: String,
    parent: Arc<dyn EngineHost>,
    name: String,
    phase: Mutex<Option<String>>,
    ceiling: SandboxMode,
    cancel: CancellationToken,
}
impl ChildHost {
    async fn prepare(&self, request: AgentRequest) -> Result<AgentSpec, String> {
        let mut spec = self.parent.resolve_agent_async(request).await?;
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
        spec.workflow_child = Some(self.id.clone());
        Ok(spec)
    }
}
impl EngineHost for ChildHost {
    fn resolve_agent(&self, request: AgentRequest) -> Result<AgentSpec, String> {
        self.parent.resolve_agent(request)
    }
    fn load_workflow(&self, reference: &WorkflowRef) -> Result<LoadedChild, String> {
        self.parent.load_workflow(reference)
    }
    fn load_workflow_async(
        &self,
        reference: WorkflowRef,
    ) -> Pin<Box<dyn Future<Output = Result<LoadedChild, String>> + Send + '_>> {
        self.parent.load_workflow_async(reference)
    }
    fn resolve_agent_async(
        &self,
        request: AgentRequest,
    ) -> Pin<Box<dyn Future<Output = Result<AgentSpec, String>> + Send + '_>> {
        self.parent.resolve_agent_async(request)
    }
    fn child_event(&self, event: RunEvent) -> wf_core::PersistFuture<'_> {
        self.parent.child_event(event)
    }
    fn control_audit(&self, audit: wf_core::ControlAudit) -> wf_core::PersistFuture<'_> {
        self.parent.control_audit(audit)
    }
    fn start_resolved_report(
        &self,
        spec: AgentSpec,
        scope: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<crate::AgentReport, crate::HostError>> + Send + '_>>
    {
        Box::pin(async move {
            let cancel = self.cancel.child_token();
            let attempt = self.parent.start_resolved_report(spec, cancel.clone());
            tokio::pin!(attempt);
            tokio::select! {
                biased;
                () = scope.cancelled() => { cancel.cancel(); attempt.await }
                result = &mut attempt => result,
            }
        })
    }
    fn repo_read(&self, request: crate::RepoRequest) -> crate::runtime::HostReadFuture<'_> {
        self.parent.repo_read(request)
    }
    fn team_request(&self, actor: String, request: Value) -> crate::runtime::HostReadFuture<'_> {
        self.parent.team_request(actor, request)
    }

    fn open_session(
        self: Arc<Self>,
        request: AgentRequest,
    ) -> wf_core::BackendFuture<'static, Result<Arc<dyn crate::EngineSession>, crate::HostError>>
    {
        Box::pin(async move {
            let spec = self
                .prepare(request)
                .await
                .map_err(crate::HostError::Catchable)?;
            self.open_resolved_session(spec).await
        })
    }

    fn open_resolved_session(
        self: Arc<Self>,
        spec: AgentSpec,
    ) -> wf_core::BackendFuture<'static, Result<Arc<dyn crate::EngineSession>, crate::HostError>>
    {
        self.parent.clone().open_resolved_session(spec)
    }

    fn start_agent(
        &self,
        request: AgentRequest,
    ) -> Pin<Box<dyn Future<Output = Result<Value, String>> + Send + '_>> {
        Box::pin(async move {
            self.parent
                .start_resolved_agent(self.prepare(request).await?)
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
            let spec = self
                .prepare(request)
                .await
                .map_err(crate::HostError::Catchable)?;
            self.start_resolved_report(spec, scope).await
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
    fn usage(&self) -> Value {
        self.parent.usage()
    }
    fn limit(&self, message: &str) {
        self.parent.limit(message);
    }
    fn workflow_stop_token(&self) -> CancellationToken {
        self.cancel.clone()
    }
    fn stopped(&self) -> bool {
        self.cancel.is_cancelled() || self.parent.stopped()
    }
    fn failure(&self) -> Option<String> {
        self.parent.failure()
    }
}

async fn acquire_child(
    children: &ChildRuntime,
    parent: &dyn EngineHost,
    depth: usize,
    cancel: &CancellationToken,
) -> Result<tokio::sync::OwnedSemaphorePermit, String> {
    let permits = &children.permits[depth - 1];
    if let Ok(permit) = permits.clone().try_acquire_owned() {
        Ok(permit)
    } else {
        if !children.waiting_announced[depth - 1].swap(true, Ordering::Relaxed) {
            parent.limit(&format!(
                "child concurrency limit {} reached at depth {depth}; remaining children wait",
                CHILD_SLOTS[depth - 1]
            ));
        }
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err("workflow stopped".into()),
            result = permits.clone().acquire_owned() => result.map_err(|e| e.to_string()),
        }
    }
}

pub(crate) async fn run(
    reference: WorkflowRef,
    args: Value,
    input: RunInput,
    parent: Arc<dyn EngineHost>,
    ancestry: Vec<ChildFrame>,
    children: Arc<ChildRuntime>,
    scope: CancellationToken,
) -> Result<Value, String> {
    let cancel = parent.workflow_stop_token().child_token();
    let execution = run_child(
        reference,
        args,
        input,
        parent,
        ancestry,
        children,
        cancel.clone(),
    );
    tokio::pin!(execution);
    tokio::select! {
        biased;
        () = scope.cancelled() => { cancel.cancel(); execution.await }
        result = &mut execution => result,
    }
}

async fn run_child(
    reference: WorkflowRef,
    args: Value,
    mut input: RunInput,
    parent: Arc<dyn EngineHost>,
    mut ancestry: Vec<ChildFrame>,
    children: Arc<ChildRuntime>,
    cancel: CancellationToken,
) -> Result<Value, String> {
    let depth = ancestry.len() + 1;
    if depth > input.limits.max_child_depth.min(4) {
        return Err(format!(
            "child workflow exceeds depth {}",
            input.limits.max_child_depth.min(4)
        ));
    }
    if parent.stopped() || cancel.is_cancelled() {
        return Err("workflow stopped".into());
    }
    let _permit = acquire_child(&children, parent.as_ref(), depth, &cancel).await?;
    if parent.stopped() || cancel.is_cancelled() {
        return Err("workflow stopped".into());
    }
    let loaded = parent.load_workflow_async(reference).await?;
    if input.script.meta.sandbox == SandboxMode::ReadOnly
        && loaded.parsed.meta.sandbox == SandboxMode::WorkspaceWrite
    {
        return Err("child exceeds approved parent meta.sandbox".into());
    }
    let name = loaded.parsed.meta.name.clone();
    reject_cycle(input.root_identity.as_ref(), &ancestry, &loaded, &name)?;
    let id = children.next_id.fetch_add(1, Ordering::Relaxed) + 1;
    if id > 4096 {
        return Err("child workflow limit of 4096 reached".into());
    }
    let id = format!("child-{id}");
    let parent_child_id = ancestry.last().map(|frame| frame.id.clone());
    ancestry.push(ChildFrame {
        id: id.clone(),
        name: name.clone(),
        origin: loaded.source.clone(),
        digest: loaded.digest.clone(),
    });
    parent
        .child_event(RunEvent::ChildStarted {
            id: id.clone(),
            parent_child_id: parent_child_id.clone(),
            name: name.clone(),
            depth,
        })
        .await?;
    let host = Arc::new(ChildHost {
        id: id.clone(),
        parent: parent.clone(),
        name: name.clone(),
        phase: Mutex::new(None),
        ceiling: loaded.parsed.meta.sandbox,
        cancel: cancel.clone(),
    });
    let origin = loaded.source;
    let digest = loaded.digest;
    input.script = loaded.parsed;
    input.args = args;
    let value = Box::pin(crate::runtime::execute(
        input,
        host,
        ancestry,
        children.clone(),
    ))
    .await;
    let status = child_status(&value, parent.stopped() || cancel.is_cancelled());
    let stopped = status == RunStatus::Stopped;
    parent
        .child_event(RunEvent::ChildFinished {
            id,
            parent_child_id,
            name: name.clone(),
            depth,
            status,
        })
        .await?;
    if stopped {
        return Err("workflow stopped".into());
    }
    let value = value?;
    log_result(
        &children,
        parent.as_ref(),
        &name,
        (&origin, &digest),
        &value,
    );
    Ok(value)
}

fn reject_cycle(
    root: Option<&crate::WorkflowIdentity>,
    ancestry: &[ChildFrame],
    loaded: &LoadedChild,
    name: &str,
) -> Result<(), String> {
    if root.is_some_and(|root| root.matches(loaded)) {
        let chain = std::iter::once(name)
            .chain(ancestry.iter().map(|frame| frame.name.as_str()))
            .chain([name])
            .collect::<Vec<_>>()
            .join(" -> ");
        return Err(format!("child workflow cycle: {chain}"));
    }
    if let Some(first) = ancestry.iter().position(|frame| frame.matches(loaded)) {
        let chain = ancestry[first..]
            .iter()
            .map(|frame| frame.name.as_str())
            .chain([name])
            .collect::<Vec<_>>()
            .join(" -> ");
        return Err(format!("child workflow cycle: {chain}"));
    }
    Ok(())
}

fn child_status(result: &Result<Value, String>, stopped: bool) -> RunStatus {
    if stopped {
        RunStatus::Stopped
    } else {
        match result {
            Ok(_) => RunStatus::Completed,
            Err(message) => RunStatus::Failed {
                message: message.clone(),
            },
        }
    }
}

fn log_result(
    children: &ChildRuntime,
    parent: &dyn EngineHost,
    name: &str,
    (origin, digest): (&str, &str),
    value: &Value,
) {
    let json = value.to_string();
    let end = json.floor_char_boundary(json.len().min(4096));
    children.message(parent, || {
        if end < json.len() {
            parent.limit("child result log truncated at 4 KiB; returned JSON remains complete");
        }
        parent.log(&format!(
            "workflow {name} [{}; {}] => {}{}",
            origin,
            digest,
            &json[..end],
            if end < json.len() { " [truncated]" } else { "" }
        ));
    });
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
