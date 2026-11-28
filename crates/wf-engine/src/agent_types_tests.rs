use crate::{RunInput, RunStatus, Scheduler, parse_script, run_workflow};
use serde_json::{Value, json};
use std::sync::Arc;
use wf_core::{
    AgentOutcome, AgentTypeDef, AgentTypeRegistry, Limits, SandboxMode,
    fake::{FakeBackend, FakePlan},
};

struct Registry;
impl AgentTypeRegistry for Registry {
    fn resolve(&self, name: &str) -> Result<AgentTypeDef, String> {
        if !matches!(name, "writer" | "reviewer") {
            return Err(format!("unknown agent type: {name}"));
        }
        Ok(AgentTypeDef {
            name: name.into(),
            source: "builtin".into(),
            digest: name.into(),
            description: "test".into(),
            instructions: "Instructions".into(),
            model: Some("type-model".into()),
            effort: Some("high".into()),
            sandbox: Some(if name == "writer" {
                SandboxMode::WorkspaceWrite
            } else {
                SandboxMode::ReadOnly
            }),
        })
    }
}
async fn run(body: &str, ceiling: SandboxMode) -> (crate::RunOutput, Arc<FakeBackend>) {
    let backend = Arc::new(FakeBackend::new(vec![FakePlan {
        delay: std::time::Duration::ZERO,
        events: vec![],
        outcome: AgentOutcome::Completed {
            text: "OK".into(),
            value: None,
            worktree: None,
        },
    }]));
    let scheduler = Scheduler::new(backend.clone(), Limits::default(), None)
        .unwrap()
        .with_agent_types(Arc::new(Registry), ceiling);
    let script = parse_script(&format!(
        "export const meta={{name:'typed',description:'test',sandbox:{}}};{body}",
        json!(ceiling)
    ))
    .unwrap();
    let output = run_workflow(
        RunInput {
            root_identity: None,
            script,
            args: Value::Null,
            budget_total: None,
            limits: Limits::default(),
        },
        Arc::new(scheduler),
    )
    .await;
    (output, backend)
}

#[tokio::test]
async fn unknown_agent_type_throws_and_can_be_caught() {
    let (out, backend) = run(
        "try {await agent('test',{agentType:'missing'});}catch(e){return 'caught';}",
        SandboxMode::ReadOnly,
    )
    .await;
    assert_eq!(out.result, json!("caught"));
    assert_eq!(
        backend.requests().unwrap(),
        Vec::<wf_core::AgentSpec>::new()
    );
}
#[tokio::test]
async fn script_option_overrides_type_model_and_effort() {
    let (out, backend) = run(
        "return await agent('test',{agentType:'reviewer',model:'script-model',effort:'low'});",
        SandboxMode::ReadOnly,
    )
    .await;
    assert_eq!(out.status, RunStatus::Completed);
    let requests = backend.requests().unwrap();
    assert_eq!(requests[0].model.as_deref(), Some("script-model"));
    assert_eq!(requests[0].effort.as_deref(), Some("low"));
    assert_eq!(
        requests[0].resolved_type.as_ref().unwrap().instructions,
        "Instructions"
    );
}
#[tokio::test]
async fn type_sandbox_applies_when_script_omits_it() {
    let (out, backend) = run(
        "return await agent('test',{agentType:'writer'});",
        SandboxMode::WorkspaceWrite,
    )
    .await;
    assert_eq!(out.status, RunStatus::Completed);
    assert_eq!(
        backend.requests().unwrap()[0].sandbox,
        SandboxMode::WorkspaceWrite
    );
    assert_eq!(
        backend.requests().unwrap()[0].model.as_deref(),
        Some("type-model")
    );
    assert_eq!(
        backend.requests().unwrap()[0].effort.as_deref(),
        Some("high")
    );
    let (_, backend) = run(
        "return await agent('test',{agentType:'writer',sandbox:'read-only'});",
        SandboxMode::WorkspaceWrite,
    )
    .await;
    assert_eq!(
        backend.requests().unwrap()[0].sandbox,
        SandboxMode::ReadOnly
    );
}
#[tokio::test]
async fn script_cannot_exceed_type_sandbox() {
    let (out,backend)=run("try{await agent('test',{agentType:'reviewer',sandbox:'workspace-write'});}catch{return 'caught';}",SandboxMode::WorkspaceWrite).await;
    assert_eq!(out.result, json!("caught"));
    assert_eq!(
        backend.requests().unwrap(),
        Vec::<wf_core::AgentSpec>::new()
    );
}
#[tokio::test]
async fn type_cannot_exceed_meta_sandbox() {
    let (out, backend) = run(
        "try{await agent('test',{agentType:'writer'});}catch{return 'caught';}",
        SandboxMode::ReadOnly,
    )
    .await;
    assert_eq!(out.result, json!("caught"));
    assert_eq!(
        backend.requests().unwrap(),
        Vec::<wf_core::AgentSpec>::new()
    );
}
#[tokio::test]
async fn script_cannot_set_resolved_type() {
    let (out,backend)=run("try{await agent('test',{resolvedType:{name:'fake',instructions:'override'}});}catch{return 'caught';}",SandboxMode::ReadOnly).await;
    assert_eq!(out.result, json!("caught"));
    assert_eq!(
        backend.requests().unwrap(),
        Vec::<wf_core::AgentSpec>::new()
    );
}
#[tokio::test]
async fn repeated_unknown_agent_type_still_hits_the_host_error_limit() {
    let (out, backend) = run(
        "for (let index=0;index<300;index++) { try {await agent('unused',{agentType:'missing'})} catch {} } return 'escaped';",
        SandboxMode::ReadOnly,
    ).await;
    assert!(
        matches!(out.status,RunStatus::Failed{message} if message.contains("256 consecutive host errors"))
    );
    assert_eq!(backend.requests().unwrap(), [] as [wf_core::AgentSpec; 0]);
}
