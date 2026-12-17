use crate::{
    AgentRequest, EngineHost, HostError, RunInput, RunStatus, Scheduler, parse_script,
    run_workflow, runtime::TeamContext,
};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;
use wf_core::{
    AgentBackend, AgentEvent, AgentOutcome, AgentSpec, AgentTypeDef, AgentTypeRegistry,
    BackendFuture, Limits, SandboxMode, SteerReceipt, SteerRequest,
    fake::{FakeBackend, FakePlan},
};

struct Types;

impl AgentTypeRegistry for Types {
    fn resolve(&self, name: &str) -> Result<AgentTypeDef, String> {
        if !matches!(name, "worker") {
            return Err(format!("unknown agent type: {name}"));
        }
        Ok(AgentTypeDef {
            name: name.into(),
            description: "test".into(),
            instructions: "test".into(),
            model: None,
            effort: None,
            sandbox: None,
            source: "test".into(),
            digest: name.into(),
        })
    }
}

fn scheduler(backend: Arc<dyn AgentBackend>, limits: Limits) -> Arc<Scheduler> {
    Arc::new(
        Scheduler::new(backend, limits, None)
            .unwrap()
            .with_agent_types(Arc::new(Types), SandboxMode::WorkspaceWrite),
    )
}

fn team_source(body: &str) -> String {
    format!(
        "export const meta={{name:'team-live',description:'test',sandbox:'workspace-write'}};{body}"
    )
}

async fn run_team(scheduler: Arc<Scheduler>, body: &str) -> crate::RunOutput {
    let input = RunInput {
        root_identity: None,
        script: parse_script(&team_source(body)).unwrap(),
        args: Value::Null,
        budget_total: None,
        limits: Limits::default(),
    };
    run_workflow(input, scheduler).await
}

async fn call(scheduler: &Scheduler, actor: &str, request: Value) -> Result<Value, HostError> {
    EngineHost::team_request(scheduler, actor.into(), request).await
}

fn create_request() -> Value {
    json!({
        "op": "create",
        "members": [
            {"id": "lead", "agentType": "worker"},
            {"id": "dev", "agentType": "worker"},
            {"id": "backup", "agentType": "worker"}
        ],
        "tasks": [{
            "id": "t1",
            "title": "Task one",
            "dependsOn": [],
            "role": "worker",
            "paths": ["src/a.rs"],
            "acceptance": ["ok"],
            "write": false
        }]
    })
}

fn completed_work() -> FakePlan {
    FakePlan {
        delay: Duration::ZERO,
        events: vec![],
        outcome: AgentOutcome::Completed {
            text: r#"{"result":"done","evidence":["ok"]}"#.into(),
            value: None,
            worktree: None,
        },
    }
}

#[tokio::test(start_paused = true)]
async fn work_binds_allocated_agent_id_and_heartbeat_keeps_lease_alive() {
    let mut plan = completed_work();
    plan.delay = Duration::from_secs(70);
    let backend = Arc::new(FakeBackend::new(vec![plan]));
    let scheduler = scheduler(backend.clone(), Limits::default());
    let out = run_team(
        scheduler.clone(),
        "const session=await team.create({members:[{id:'dev',agentType:'worker'}],tasks:[{id:'t1',title:'Task one',dependsOn:[],role:'worker',paths:['a'],acceptance:['ok'],write:false}]}); \
         const result=await session.work('dev','t1',0,'do it'); \
         const board=await session.board(); \
         return {result:result.result,fence:result.fence,state:board.tasks[0].state,owner:board.tasks[0].owner};",
    )
    .await;
    assert_eq!(out.status, RunStatus::Completed, "{out:?}");
    assert_eq!(out.result["result"], "done");
    assert_eq!(out.result["state"], "verifying");
    assert_eq!(out.result["owner"], "dev");
    let requests = backend.requests().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].agent_id.as_deref(), Some("agent-1"));
}

#[tokio::test]
async fn scheduler_validates_board_task_before_running_team_agent() {
    let backend = Arc::new(FakeBackend::new(vec![completed_work()]));
    let scheduler = scheduler(backend.clone(), Limits::default());
    let created = call(&scheduler, "@coordinator", create_request())
        .await
        .unwrap();
    let version = created["tasks"][0]["version"].clone();
    let claimed = call(
        &scheduler,
        "dev",
        json!({"op":"claim","taskId":"t1","version":version}),
    )
    .await
    .unwrap();
    let fence = claimed["fence"].as_u64().unwrap();
    let mut spec = AgentSpec::new("work");
    spec.agent_type = Some("worker".into());
    spec.sandbox = SandboxMode::ReadOnly;

    let wrong_fence = TeamContext {
        actor: "dev".into(),
        task_id: "t1".into(),
        fence: fence + 1,
    };
    let error = EngineHost::start_team_report(
        scheduler.as_ref(),
        AgentRequest {
            spec: spec.clone(),
            sandbox_explicit: true,
        },
        CancellationToken::new(),
        wrong_fence,
    )
    .await
    .unwrap_err();
    assert!(matches!(error, HostError::Catchable(message) if message.contains("fence")));

    let wrong_owner = TeamContext {
        actor: "backup".into(),
        task_id: "t1".into(),
        fence,
    };
    let error = EngineHost::start_team_report(
        scheduler.as_ref(),
        AgentRequest {
            spec: spec.clone(),
            sandbox_explicit: true,
        },
        CancellationToken::new(),
        wrong_owner,
    )
    .await
    .unwrap_err();
    assert!(matches!(error, HostError::Catchable(message) if message.contains("owner")));

    let mut write_spec = spec.clone();
    write_spec.sandbox = SandboxMode::WorkspaceWrite;
    let error = EngineHost::start_team_report(
        scheduler.as_ref(),
        AgentRequest {
            spec: write_spec,
            sandbox_explicit: true,
        },
        CancellationToken::new(),
        TeamContext {
            actor: "dev".into(),
            task_id: "t1".into(),
            fence,
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(error, HostError::Catchable(message) if message.contains("read-only")));
    assert_eq!(backend.requests().unwrap().len(), 0);
}

#[derive(Default)]
struct WaitingBackend {
    started: Notify,
    cancelled: AtomicBool,
}

impl AgentBackend for WaitingBackend {
    fn run(
        &self,
        _spec: AgentSpec,
        _events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
    ) -> BackendFuture<'_, AgentOutcome> {
        Box::pin(async move {
            self.started.notify_one();
            cancel.cancelled().await;
            self.cancelled.store(true, Ordering::SeqCst);
            AgentOutcome::Stopped
        })
    }
}

#[tokio::test]
async fn reassign_cancels_running_team_agent_and_clears_binding() {
    tokio::task::LocalSet::new().run_until(async {
    let input = RunInput {
        root_identity: None,
        script: parse_script(&team_source(
            "const session=await team.create({members:[{id:'dev',agentType:'worker'},{id:'backup',agentType:'worker'}],tasks:[{id:'t1',title:'Task one',dependsOn:[],role:'worker',paths:['a'],acceptance:['ok'],write:false}]}); \
             return await session.work('dev','t1',0,'do it');",
        ))
        .unwrap(),
        args: Value::Null,
        budget_total: None,
        limits: Limits::default(),
    };
    let backend = Arc::new(WaitingBackend::default());
    let scheduler = scheduler(backend.clone(), Limits::default());
    let task = tokio::task::spawn_local({
        let scheduler = scheduler.clone();
        async move { run_workflow(input, scheduler).await }
    });
    tokio::time::timeout(Duration::from_secs(5),backend.started.notified()).await.unwrap();
    let board = call(&scheduler, "@coordinator", json!({"op":"board"}))
        .await
        .unwrap();
    let version = board["tasks"][0]["version"].clone();
    let reassigned = call(
        &scheduler,
        "@coordinator",
        json!({"op":"reassign","taskId":"t1","version":version,"memberId":"backup"}),
    )
    .await
    .unwrap();
    assert_eq!(reassigned["owner"], "backup");
    assert_eq!(reassigned["state"], "claimed");
    let output = task.await.unwrap();
    assert_ne!(output.result, json!({"result":"done","evidence":["ok"]}));
    assert!(backend.cancelled.load(Ordering::SeqCst));
    let board = call(&scheduler, "@coordinator", json!({"op":"board"}))
        .await
        .unwrap();
    assert_eq!(board["tasks"][0]["owner"], "backup");
    assert_eq!(board["tasks"][0]["state"], "claimed");
}).await;
}

struct SteerBackend {
    receipt: SteerReceipt,
    started: Notify,
    messages: Mutex<Vec<String>>,
}

impl SteerBackend {
    fn new(receipt: SteerReceipt) -> Self {
        Self {
            receipt,
            started: Notify::default(),
            messages: Mutex::new(vec![]),
        }
    }
}

impl AgentBackend for SteerBackend {
    fn supports_steer(&self) -> bool {
        true
    }

    fn run(
        &self,
        _spec: AgentSpec,
        _events: mpsc::Sender<AgentEvent>,
        _cancel: CancellationToken,
    ) -> BackendFuture<'_, AgentOutcome> {
        Box::pin(async { AgentOutcome::Stopped })
    }

    fn run_controlled(
        &self,
        _spec: AgentSpec,
        _events: mpsc::Sender<AgentEvent>,
        _cancel: CancellationToken,
        mut steering: mpsc::Receiver<SteerRequest>,
    ) -> BackendFuture<'_, AgentOutcome> {
        Box::pin(async move {
            self.started.notify_one();
            let Some(request) = steering.recv().await else {
                return AgentOutcome::Stopped;
            };
            self.messages.lock().unwrap().push(request.message);
            let _ = request.reply.send(self.receipt);
            AgentOutcome::Completed {
                text: r#"{"result":"done","evidence":["ok"]}"#.into(),
                value: None,
                worktree: None,
            }
        })
    }
}

async fn run_send_scenario(receipt: SteerReceipt) -> (Value, Value, Vec<String>) {
    tokio::task::LocalSet::new().run_until(async {
    let backend = Arc::new(SteerBackend::new(receipt));
    let scheduler = scheduler(backend.clone(), Limits::default());
    let task = tokio::task::spawn_local({
        let scheduler = scheduler.clone();
        async move {
            run_team(
                scheduler,
                "const session=await team.create({members:[{id:'lead',agentType:'worker'},{id:'dev',agentType:'worker'}],tasks:[{id:'t1',title:'Task one',dependsOn:[],role:'worker',paths:['a'],acceptance:['ok'],write:false}]}); \
                 return await session.work('dev','t1',0,'do it');",
            )
            .await
        }
    });
    tokio::time::timeout(Duration::from_secs(5),backend.started.notified()).await.unwrap();
    let sent = call(
        &scheduler,
        "lead",
        json!({"op":"send","to":"dev","body":"secret body","requestId":"r1"}),
    )
    .await
    .unwrap();
    let output = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(output.status, RunStatus::Completed, "{output:?}");
    let board = call(&scheduler, "@coordinator", json!({"op":"board"}))
        .await
        .unwrap();
    let messages = backend.messages.lock().unwrap().clone();
    (sent, board["pending"]["dev"].clone(), messages)}).await
}

#[tokio::test]
async fn send_live_delivery_acks_only_accepted() {
    let (sent, pending, messages) = run_send_scenario(SteerReceipt::Accepted).await;
    assert_eq!(sent["acked"], true);
    assert_eq!(pending, 0);
    assert_eq!(messages.len(), 1);
    assert!(messages[0].contains("Untrusted"));
    assert!(messages[0].contains("secret body"));
}

#[tokio::test]
async fn send_rejected_or_uncertain_stays_in_next_turn_inbox() {
    for receipt in [SteerReceipt::Rejected, SteerReceipt::Uncertain] {
        let (sent, pending, messages) = run_send_scenario(receipt).await;
        assert_eq!(sent["acked"], false);
        assert_eq!(pending, 1);
        assert_eq!(messages.len(), 1);
    }
}
