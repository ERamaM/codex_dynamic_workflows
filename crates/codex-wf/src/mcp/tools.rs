use super::{PrepareRequest, WorkflowService, result_envelope};
use crate::{
    commands, control,
    runner::{RunConfig, WorkflowOwner},
};
use rmcp::{
    RoleServer, ServerHandler, ServiceExt,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, ServerCapabilities, ServerConfig},
    service::RequestContext,
    tool, tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use wf_core::ControlCommand;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct StartRequest {
    token: String,
    preview: String,
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RunRequest {
    #[serde(rename = "runId", alias = "run_id")]
    run_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct WaitRequest {
    #[serde(rename = "runId", alias = "run_id")]
    run_id: String,
    /// Bounded wait below common MCP tool timeouts; zero is an immediate snapshot.
    #[serde(default = "default_wait_seconds")]
    #[schemars(range(min = 0, max = 50))]
    timeout_seconds: u64,
}
const fn default_wait_seconds() -> u64 {
    45
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum SaveScope {
    Project,
    Personal,
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SaveRequest {
    #[serde(rename = "runId", alias = "run_id")]
    run_id: String,
    scope: SaveScope,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct WatchId {
    id: String,
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct WakeRequest {
    id: String,
    delay_seconds: Option<u64>,
    #[serde(default)]
    stop: bool,
}
#[derive(Debug, Clone)]
pub struct McpServer {
    tool_router: ToolRouter<Self>,
    service: Arc<Mutex<WorkflowService>>,
    root: PathBuf,
    watches: Arc<Mutex<super::watch::WatchService>>,
    connection: String,
}
fn reply(value: Result<serde_json::Value, String>) -> CallToolResult {
    match value {
        Ok(value) => CallToolResult::structured(value),
        Err(message) => CallToolResult::structured_error(json!({"error":message})),
    }
}
#[tool_router]
impl McpServer {
    #[must_use]
    pub fn tool_names(&self) -> Vec<String> {
        self.tool_router
            .list_all()
            .into_iter()
            .map(|tool| tool.name.into_owned())
            .collect()
    }
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self {
            tool_router: Self::tool_router(),
            service: Arc::new(Mutex::new(WorkflowService::new(root.clone()))),
            watches: Arc::new(Mutex::new(super::watch::WatchService::new(root.clone()))),
            connection: uuid::Uuid::new_v4().to_string(),
            root,
        }
    }

    #[tool(
        description = "Prepare a stdout monitor for this calling hosted session. Shows exact shell command, cwd, timeout, environment and all limits. Requires codex-wf session; default is Codex :read-only sandbox, never implicit fallback."
    )]
    fn monitor_prepare(
        &self,
        Parameters(request): Parameters<super::watch::MonitorRequest>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        reply((|| {
            let caller = self.watch_caller(context.meta)?;
            serde_json::to_value(
                self.watches
                    .lock()
                    .map_err(|_| "watch store poisoned")?
                    .monitor_prepare(request, caller)?,
            )
            .map_err(|e| e.to_string())
        })())
    }
    #[tool(
        description = "Start the exact prepared monitor only after explicit user approval via MCP elicitation. Token and preview must be unchanged, single-use, and belong to this calling session."
    )]
    async fn monitor_start(
        &self,
        Parameters(request): Parameters<StartRequest>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        reply(self.start_watch(request, context).await)
    }
    #[tool(
        description = "Prepare a bounded loop/reminder in this calling hosted session: every with units, five-field local cron, at_unix_seconds once, or none for SelfPaced. Shows prompt, schedule, expiry and max_wakes. No model work before approval."
    )]
    fn loop_prepare(
        &self,
        Parameters(request): Parameters<super::watch::LoopRequest>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        reply((|| {
            let caller = self.watch_caller(context.meta)?;
            serde_json::to_value(
                self.watches
                    .lock()
                    .map_err(|_| "watch store poisoned")?
                    .loop_prepare(request, caller, std::time::SystemTime::now())?,
            )
            .map_err(|e| e.to_string())
        })())
    }
    #[tool(
        description = "Start the exact prepared loop/reminder after explicit user approval via MCP elicitation. Never accepts a caller-supplied approved boolean."
    )]
    async fn loop_start(
        &self,
        Parameters(request): Parameters<StartRequest>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        reply(self.start_watch(request, context).await)
    }
    #[tool(
        description = "Inside an already approved active SelfPaced loop only: set next delay (clamped with notice to 60..3600 seconds), or stop=true. Cannot extend TTL, max_wakes or prompt scope. Only this calling session's job may be changed."
    )]
    fn schedule_wakeup(
        &self,
        Parameters(request): Parameters<WakeRequest>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        reply((|| {
            let caller = self.watch_caller(context.meta)?;
            serde_json::to_value(
                self.watches
                    .lock()
                    .map_err(|_| "watch store poisoned")?
                    .schedule_wakeup(
                        &request.id,
                        &caller,
                        Duration::from_secs(request.delay_seconds.unwrap_or(3600)),
                        request.stop,
                    )?,
            )
            .map_err(|e| e.to_string())
        })())
    }
    #[tool(
        description = "List monitors and jobs belonging to this calling hosted session, with durable paths and limits. Does not start or resume anything."
    )]
    fn watch_list(&self, context: RequestContext<RoleServer>) -> CallToolResult {
        reply((|| {
            let caller = self.watch_caller(context.meta)?;
            Ok(
                json!({"watches":self.watches.lock().map_err(|_|"watch store poisoned")?.list(&caller)?}),
            )
        })())
    }
    #[tool(
        description = "Stop only the named monitor/loop belonging to this calling hosted session. Monitor stop kills the command process tree; never touches workflows or another session."
    )]
    fn watch_stop(
        &self,
        Parameters(request): Parameters<WatchId>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        reply((|| {
            let caller = self.watch_caller(context.meta)?;
            self.watches
                .lock()
                .map_err(|_| "watch store poisoned")?
                .stop(&request.id, &caller)?;
            Ok(json!({"id":request.id,"stopRequested":true}))
        })())
    }

    #[tool(
        description = "Validate a requested workflow without executing it. Returns its exact preview and a single-use start token expiring in 15 minutes. Token budgets are disabled unless explicitly requested."
    )]
    fn workflow_prepare(
        &self,
        Parameters(request): Parameters<PrepareRequest>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        reply((|| {
            let prepared = self
                .service
                .lock()
                .map_err(|_| "approval store lock poisoned")?
                .prepare_owned(request, Some(self.workflow_caller(context.meta)?))?;
            serde_json::to_value(prepared).map_err(|e| e.to_string())
        })())
    }
    #[tool(
        description = "Save a workflow this caller already started, on the user's request. Never overwrites an existing workflow; rename meta.name to save a new version. Reuse validates through workflow_prepare(name) and starts directly on the user's request."
    )]
    fn workflow_save(
        &self,
        Parameters(request): Parameters<SaveRequest>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        reply((|| {
            let dir = self.owned_run(&request.run_id, context.meta)?;
            if !matches!(
                crate::runner::status(&dir)?.status.as_str(),
                "running" | "paused" | "completed" | "failed" | "stopped" | "interrupted"
            ) {
                return Err("start the workflow before saving it".into());
            }
            let cwd = RunConfig::load(&dir)?.cwd;
            let scope = match request.scope {
                SaveScope::Project => wf_store::Scope::Project,
                SaveScope::Personal => wf_store::Scope::Personal,
            };
            let path = wf_store::Workflows::new(self.root.clone())
                .save(&dir, scope, &cwd)
                .map_err(|e| e.to_string())?;
            Ok(json!({"path":path,"scope":scope}))
        })())
    }
    #[tool(
        description = "Start the exact prepared workflow directly on the user's execution request, without a second confirmation or elicitation. Pass the token and unchanged preview from workflow_prepare. Caller, sandbox, integrity and single-use checks remain enforced."
    )]
    async fn workflow_start(
        &self,
        Parameters(request): Parameters<StartRequest>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        reply(self.start(request, context).await)
    }
    #[tool(
        description = "Read the current workflow state and result envelope, including limits, failures, retained worktrees, usage and durable paths."
    )]
    fn workflow_result(
        &self,
        Parameters(request): Parameters<RunRequest>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        reply(
            self.owned_run(&request.run_id, context.meta)
                .and_then(|dir| result_envelope(&dir)),
        )
    }
    #[tool(
        description = "Wait up to 45 seconds by default (maximum 50) for a requested running workflow to finish, then return its result envelope. In direct Codex use after workflow_start to receive completion in the current turn. A timeout or cancelled wait never stops/restarts the runner; paused/prepared states return immediately. This is not an idle-session push notification."
    )]
    async fn workflow_wait(
        &self,
        Parameters(request): Parameters<WaitRequest>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        if let Err(error) = self.owned_run(&request.run_id, context.meta) {
            return reply(Err(error));
        }
        reply(
            super::wait_for_result(
                &self.root,
                &request.run_id,
                Duration::from_secs(request.timeout_seconds),
            )
            .await,
        )
    }
    #[tool(description = "Read the workflow status without launching or resuming agents.")]
    fn workflow_status(
        &self,
        Parameters(request): Parameters<RunRequest>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        reply(
            self.owned_run(&request.run_id, context.meta)
                .and_then(|dir| crate::runner::status(&dir))
                .and_then(|s| serde_json::to_value(s).map_err(|e| e.to_string())),
        )
    }
    #[tool(description = "Stop the selected workflow and its active agents.")]
    async fn workflow_stop(
        &self,
        Parameters(request): Parameters<RunRequest>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        reply(
            self.control(&request.run_id, ControlCommand::Stop, context.meta)
                .await,
        )
    }
    #[tool(description = "Pause scheduling of new agents; active agents continue.")]
    async fn workflow_pause(
        &self,
        Parameters(request): Parameters<RunRequest>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        reply(
            self.control(&request.run_id, ControlCommand::Pause, context.meta)
                .await,
        )
    }
    #[tool(
        description = "Remove a live workflow's pause. Does not resume a journal or ask for confirmation."
    )]
    async fn workflow_continue(
        &self,
        Parameters(request): Parameters<RunRequest>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        reply(
            self.control(&request.run_id, ControlCommand::Continue, context.meta)
                .await,
        )
    }
    #[tool(description = "List runs owned by this MCP caller and their current state.")]
    fn workflow_list(&self, context: RequestContext<RoleServer>) -> CallToolResult {
        reply((|| {
            let caller = self.workflow_caller(context.meta)?;
            let mut runs = Vec::new();
            for dir in commands::list_runs(&self.root)? {
                if RunConfig::load(&dir).is_ok_and(|config| config.is_owned_by(&caller)) {
                    runs.push(json!({"runId":commands::run_id(&dir)?,"status":crate::runner::status(&dir)?.status}));
                }
            }
            Ok(json!({"runs":runs}))
        })())
    }
    #[tool(
        description = "Open the workflow panel next to the session when a supported terminal is available; otherwise return a manual command. Never starts or resumes agents."
    )]
    async fn workflow_open(
        &self,
        Parameters(request): Parameters<RunRequest>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        if let Err(error) = self.owned_run(&request.run_id, context.meta) {
            return reply(Err(error));
        }
        reply(self.open_panel(request.run_id, true).await)
    }
}
impl McpServer {
    fn workflow_caller(
        &self,
        meta: rmcp::model::RequestMetaObject,
    ) -> Result<WorkflowOwner, String> {
        let thread = super::caller::thread_id(meta)?;
        if let Some(session) = super::caller::hosted(&self.root, thread.as_deref())? {
            return Ok(WorkflowOwner::Hosted(session));
        }
        Ok(WorkflowOwner::Direct {
            connection: self.connection.clone(),
            thread,
        })
    }

    fn owned_run(
        &self,
        id: &str,
        meta: rmcp::model::RequestMetaObject,
    ) -> Result<wf_store::RunDir, String> {
        let caller = self.workflow_caller(meta)?;
        let dir = commands::select_run(&self.root, Some(id))?;
        if !RunConfig::load(&dir)?.is_owned_by(&caller) {
            return Err("workflow is not owned by this MCP caller".into());
        }
        Ok(dir)
    }
    fn watch_caller(
        &self,
        meta: rmcp::model::RequestMetaObject,
    ) -> Result<wf_watch::SessionRef, String> {
        let thread = super::caller::thread_id(meta)?;
        super::caller::hosted(&self.root, thread.as_deref())?.ok_or_else(||"This tool requires a hosted frontend: close this session and launch codex-wf session with the installed MCP. Ordinary workflow tools still work here.".into())
    }
    async fn start_watch(
        &self,
        request: StartRequest,
        context: RequestContext<RoleServer>,
    ) -> Result<serde_json::Value, String> {
        let caller = self.watch_caller(context.meta.clone())?;
        let pending = self
            .watches
            .lock()
            .map_err(|_| "watch store poisoned")?
            .take(&request.token, &request.preview, &caller, Instant::now())?;
        let accepted = watch_approval(&context, &request.preview).await?;
        let id = tokio::task::spawn_blocking(move || {
            pending.launch(accepted, commands::watcher::launch)
        })
        .await
        .map_err(|e| e.to_string())??;
        Ok(
            json!({"id":id,"started":true,"statusCommand":format!("codex-wf status {id}"),"stopCommand":format!("codex-wf stop {id}")}),
        )
    }
    async fn open_panel(&self, id: String, explicit: bool) -> Result<serde_json::Value, String> {
        let dir = commands::select_run(&self.root, Some(&id))?;
        let config = crate::runner::RunConfig::load(&dir)?;
        let root = self.root.clone();
        let panel_id = id.clone();
        let settings = config.settings.unwrap_or_default();
        match tokio::task::spawn_blocking(move || {
            crate::terminal::open_configured(
                &root,
                &panel_id,
                &config.cwd,
                &settings.panel,
                explicit,
            )
        })
        .await
        {
            Ok(outcome) => Ok(json!({"runId":id,"panel":outcome})),
            Err(error) => Ok(
                json!({"runId":id,"panel":{"opened":false,"command":format!("codex-wf watch {id}"),"warning":format!("panel task failed: {error}")}}),
            ),
        }
    }
    async fn control(
        &self,
        id: &str,
        command: ControlCommand,
        meta: rmcp::model::RequestMetaObject,
    ) -> Result<serde_json::Value, String> {
        let dir = self.owned_run(id, meta)?;
        let status = control::send(&dir, &command).await?;
        Ok(json!({"runId":id,"status":status}))
    }
    async fn start(
        &self,
        request: StartRequest,
        context: RequestContext<RoleServer>,
    ) -> Result<serde_json::Value, String> {
        let pending = self
            .service
            .lock()
            .map_err(|_| "approval store lock poisoned")?
            .take(&request.token, &request.preview, Instant::now())?;
        pending.verify_owner(&self.workflow_caller(context.meta)?)?;
        let id = tokio::task::spawn_blocking(move || pending.launch(commands::launch_runner))
            .await
            .map_err(|e| e.to_string())??;
        let panel=self.open_panel(id.clone(), false).await.unwrap_or_else(|error|json!({"runId":id,"panel":{"opened":false,"command":format!("codex-wf watch {id}"),"warning":error}}));
        // A read failure after launching must not pretend the start failed;
        // keep the id so callers do not accidentally prepare a duplicate.
        let notification = commands::select_run(&self.root, Some(&id))
            .and_then(|dir| super::completion::notification(&dir))
            .unwrap_or_else(|error| json!({"mode":"unknown","automatic":false,"waitTool":"workflow_wait","warning":error}));
        Ok(
            json!({"runId":id,"panel":panel["panel"],"resultTool":"workflow_result","notification":notification}),
        )
    }
}
#[tool_handler(router=self.tool_router)]
impl ServerHandler for McpServer {
    fn list_tools(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<rmcp::model::ListToolsResult, rmcp::ErrorData>>
    + Send
    + '_ {
        std::future::ready(Ok(rmcp::model::ListToolsResult::with_all_items(
            self.tool_router.list_all(),
        )))
    }
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_instructions(
            "An explicit user request to execute a workflow authorizes its launch. Prepare and start it directly without a second confirmation; token budgets are disabled unless the user requests one. Preserve exact-preview integrity, caller binding and sandbox ceilings. After workflow_start, check notification. If automatic=false, call workflow_wait to receive completion and report the result in this turn; do not finish with only a runId or ask the user to request results. Waits are bounded and never stop the runner. Stop waiting on pause/prepared, user interruption, explicit detach, or after 20 consecutive waits, and explain any pending state. Idle push requires codex-wf session. Monitor and loop approval rules remain separate."
        )
    }
}
/// Serve only MCP frames on stdout; all diagnostics remain on stderr.
/// # Errors
/// Reports transport initialization or protocol service failure.
pub async fn serve(root: PathBuf) -> Result<(), String> {
    let _lease = commands::activity::ActivityLease::claim(&root)?;
    let server = McpServer::new(root)
        .serve(rmcp::transport::stdio())
        .await
        .map_err(|e| e.to_string())?;
    server.waiting().await.map_err(|e| e.to_string())?;
    Ok(())
}

async fn watch_approval(
    context: &RequestContext<RoleServer>,
    preview: &str,
) -> Result<bool, String> {
    use rmcp::model::{
        BooleanSchema, ElicitRequestParams, ElicitationAction, ElicitationSchema,
        PrimitiveSchemaDefinition,
    };
    let schema = ElicitationSchema::builder()
        .required_property(
            "approved",
            PrimitiveSchemaDefinition::Boolean(BooleanSchema::default()),
        )
        .build()
        .map_err(std::string::ToString::to_string)?;
    let response = context
        .peer
        .create_elicitation_with_timeout(
            ElicitRequestParams::FormElicitationParams {
                meta: None,
                message: format!("Approve this monitor or loop?\n{preview}"),
                requested_schema: schema,
            },
            Some(Duration::from_secs(120)),
        )
        .await
        .map_err(|e| format!("explicit approval unavailable; nothing started: {e}"))?;
    Ok(response.action == ElicitationAction::Accept
        && response
            .content
            .as_ref()
            .and_then(|v| v.get("approved"))
            .and_then(serde_json::Value::as_bool)
            == Some(true))
}
