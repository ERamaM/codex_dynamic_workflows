use super::{
    EngineHost, HostError, ReusePolicy, RunInput, RunStatus, Scheduler, parse_script, run_workflow,
    team_status,
};
use serde_json::{Value, json};
use std::sync::Arc;
use wf_core::{Limits, fake::FakeBackend};
use wf_store::{JournalEntry, RunDir, RunSink};

struct TestTypes;
impl wf_core::AgentTypeRegistry for TestTypes {
    fn resolve(&self, name: &str) -> Result<wf_core::AgentTypeDef, String> {
        Ok(wf_core::AgentTypeDef {
            name: name.into(),
            source: "builtin".into(),
            digest: name.into(),
            description: "fixture".into(),
            instructions: "Check carefully".into(),
            model: None,
            effort: None,
            sandbox: Some(wf_core::SandboxMode::ReadOnly),
        })
    }
}

#[tokio::test]
async fn team_work_and_verification_span_real_host_and_durable_board() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "team-full").unwrap();
    let sink = Arc::new(RunSink::acquire(&dir).unwrap());
    let replies = [
        json!({"result":"work-output","evidence":["checked-line-17"]}),
        json!({"approved":true,"reason":"ok"}),
    ];
    let backend = Arc::new(FakeBackend::new(
        replies
            .into_iter()
            .map(|value| wf_core::fake::FakePlan {
                delay: std::time::Duration::ZERO,
                events: vec![],
                outcome: wf_core::AgentOutcome::Completed {
                    text: value.to_string(),
                    value: Some(value),
                    worktree: None,
                },
            })
            .collect(),
    ));
    let scheduler = Scheduler::new(backend.clone(), Limits::default(), None)
        .unwrap()
        .with_sink(sink)
        .with_agent_types(Arc::new(TestTypes), wf_core::SandboxMode::ReadOnly);
    let source = "export const meta={name:'team-full',description:'flow'};
    const t=await team.create({members:args.members,tasks:args.tasks});
    const task=(await t.board()).tasks[0];
    const out=await t.work('lead',task.id,task.version,'implement');
    await t.review('dev',task.id,out.fence,'verify');
    return (await t.board()).tasks[0].state;";
    let out = run_workflow(
        RunInput {
            root_identity: None,
            script: parse_script(source).unwrap(),
            args: plan(),
            budget_total: None,
            limits: Limits::default(),
        },
        Arc::new(scheduler),
    )
    .await;
    assert_eq!(out.status, RunStatus::Completed, "{out:?}");
    assert_eq!(out.result, "done");
    let entries = wf_store::read_journal(dir.journal_path()).unwrap();
    let status = team_status(&entries).unwrap().unwrap();
    assert_eq!(status["tasks"][0]["owner"], "lead");
    assert_eq!(status["tasks"][0]["agentId"], "agent-1");
    let requests = backend.requests().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].prompt.contains("checked-line-17"));
}

fn plan() -> Value {
    json!({
        "op": "create",
        "members": [
            {"id": "lead", "agentType": "lead"},
            {"id": "dev", "agentType": "dev"}
        ],
        "tasks": [{
            "id": "t1",
            "title": "Task one",
            "dependsOn": [],
            "role": "lead",
            "paths": ["src/a.rs"],
            "acceptance": ["ok"],
            "write": false
        }]
    })
}

async fn call(scheduler: &Scheduler, actor: &str, request: Value) -> Result<Value, HostError> {
    EngineHost::team_request(scheduler, actor.into(), request).await
}

fn journal_team_reads(entries: &[JournalEntry]) -> Vec<&wf_core::HostRead> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            JournalEntry::HostRead { read, .. } if read.occurrence == u32::MAX => Some(read),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn runtime_binds_team_and_persists_snapshot() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "team-runtime").unwrap();
    let sink = Arc::new(RunSink::acquire(&dir).unwrap());
    let scheduler = Scheduler::new(Arc::new(FakeBackend::new(vec![])), Limits::default(), None)
        .unwrap()
        .with_sink(sink);
    let source = r"
export const meta={name:'team-runtime',description:'team test'};
const members=[{id:'lead',agentType:'lead'},{id:'dev',agentType:'dev'}];
const tasks=[{id:'t1',title:'Task one',dependsOn:[],role:'lead',paths:['src/a.rs'],acceptance:['ok'],write:false}];
let board;
if (typeof team !== 'undefined') {
  const session=await team.create({members,tasks});
  board=await session.board();
} else {
  board=JSON.parse(await globalThis.__wfTeam('@coordinator', JSON.stringify({op:'create',members,tasks})));
}
return {tasks:board.tasks.length,members:board.members.length};
";
    let input = RunInput {
        root_identity: None,
        script: parse_script(source).unwrap(),
        args: Value::Null,
        budget_total: None,
        limits: Limits::default(),
    };
    let output = run_workflow(input, Arc::new(scheduler)).await;
    assert_eq!(output.status, RunStatus::Completed, "{output:?}");
    assert_eq!(output.result, json!({"tasks":1,"members":2}));
    let entries = wf_store::read_journal(dir.journal_path()).unwrap();
    assert_ne!(journal_team_reads(&entries).len(), 0);
    let status = team_status(&entries).unwrap().unwrap();
    assert_eq!(status["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(status["members"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn recovery_resumes_identical_plan_and_rejects_mismatch() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "team-recovery").unwrap();
    let sink = Arc::new(RunSink::acquire(&dir).unwrap());
    let scheduler = Scheduler::new(Arc::new(FakeBackend::new(vec![])), Limits::default(), None)
        .unwrap()
        .with_sink(sink);
    let created = call(&scheduler, "@coordinator", plan()).await.unwrap();
    let version = created["tasks"][0]["version"].clone();
    let claimed = call(
        &scheduler,
        "lead",
        json!({"op":"claim","taskId":"t1","version":version}),
    )
    .await
    .unwrap();
    assert!(claimed.get("fence").is_some());
    let claimed_board = call(&scheduler, "@coordinator", json!({"op":"board"}))
        .await
        .unwrap();
    call(
        &scheduler,
        "lead",
        json!({"op":"send","to":"dev","body":"PRIVATE_MESSAGE_BODY","requestId":"r1"}),
    )
    .await
    .unwrap();
    let entries = wf_store::read_journal(dir.journal_path()).unwrap();
    assert_ne!(journal_team_reads(&entries).len(), 0);
    let status = team_status(&entries).unwrap().unwrap();
    assert!(!status.to_string().contains("PRIVATE_MESSAGE_BODY"));

    let policy = ReusePolicy::from_journal(&entries).unwrap();
    let resumed = Scheduler::new(Arc::new(FakeBackend::new(vec![])), Limits::default(), None)
        .unwrap()
        .with_reuse(policy)
        .unwrap();
    let board = call(&resumed, "@coordinator", json!({"op":"board"}))
        .await
        .unwrap();
    assert_eq!(board["members"], claimed_board["members"]);
    assert_eq!(board["tasks"].as_array().map(Vec::len), Some(1));
    assert_eq!(board["tasks"][0]["id"], "t1");
    let resumed_create = call(&resumed, "@coordinator", plan()).await.unwrap();
    assert_eq!(resumed_create["tasks"], board["tasks"]);
    let mut mismatch = plan();
    mismatch["tasks"][0]["title"] = json!("Changed");
    let error = call(&resumed, "@coordinator", mismatch).await.unwrap_err();
    assert!(matches!(error, HostError::Catchable(message) if message.contains("match")));
}

#[tokio::test]
async fn concurrent_claims_are_serialized_and_exclusive() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "team-concurrent").unwrap();
    let controller = Scheduler::new(Arc::new(FakeBackend::new(vec![])), Limits::default(), None)
        .unwrap()
        .with_sink(Arc::new(RunSink::acquire(&dir).unwrap()));
    let create = json!({
        "op": "create",
        "members": [
            {"id": "w1", "agentType": "worker"},
            {"id": "w2", "agentType": "worker"}
        ],
        "tasks": [{
            "id": "t1",
            "title": "Shared",
            "dependsOn": [],
            "role": "worker",
            "paths": ["a"],
            "acceptance": ["ok"],
            "write": false
        }]
    });
    let created = call(&controller, "@coordinator", create).await.unwrap();
    let version = created["tasks"][0]["version"].clone();
    let request = json!({"op":"claim","taskId":"t1","version":version});
    let (first, second) = tokio::join!(
        call(&controller, "w1", request.clone()),
        call(&controller, "w2", request)
    );
    assert_eq!(usize::from(first.is_ok()) + usize::from(second.is_ok()), 1);
    assert_eq!(
        usize::from(first.is_err()) + usize::from(second.is_err()),
        1
    );
}

#[tokio::test]
async fn sender_fields_are_rejected_and_actor_is_host_bound() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "team-sender").unwrap();
    let controller = Scheduler::new(Arc::new(FakeBackend::new(vec![])), Limits::default(), None)
        .unwrap()
        .with_sink(Arc::new(RunSink::acquire(&dir).unwrap()));
    call(&controller, "@coordinator", plan()).await.unwrap();
    let error = call(
        &controller,
        "lead",
        json!({
            "op": "send",
            "to": "dev",
            "body": "hello",
            "requestId": "r1",
            "sender": "dev"
        }),
    )
    .await
    .unwrap_err();
    assert!(matches!(error, HostError::Catchable(message) if message.contains("sender")));
}

#[tokio::test]
async fn team_status_rejects_corrupt_snapshots() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "team-corrupt").unwrap();
    let controller = Scheduler::new(Arc::new(FakeBackend::new(vec![])), Limits::default(), None)
        .unwrap()
        .with_sink(Arc::new(RunSink::acquire(&dir).unwrap()));
    call(&controller, "@coordinator", plan()).await.unwrap();
    let entries = wf_store::read_journal(dir.journal_path()).unwrap();

    let mut bad_digest = entries.clone();
    for entry in &mut bad_digest {
        if let JournalEntry::HostRead { read, .. } = entry
            && read.occurrence == u32::MAX
        {
            read.sha256 = "0".repeat(64);
        }
    }
    assert!(team_status(&bad_digest).is_err());

    let mut bad_version = entries;
    for entry in &mut bad_version {
        if let JournalEntry::HostRead { read, .. } = entry
            && read.occurrence == u32::MAX
        {
            if let Ok(value) = &mut read.result {
                value["version"] = json!(999);
            }
            let payload = serde_json::to_vec(&read.result).unwrap();
            read.sha256 = crate::team_host::digest_hex(&payload);
        }
    }
    let error = team_status(&bad_version).unwrap_err();
    assert!(error.contains("version"));
}

#[test]
fn team_status_returns_none_without_team_snapshots() {
    assert_eq!(team_status(&[]).unwrap(), None);
}

fn m18_input(mode: &str) -> Value {
    json!({
        "goal": "audit module",
        "scope": ["src"],
        "constraints": ["offline"],
        "acceptance": ["findings"],
        "mode": mode
    })
}

fn m18_task(id: &str, title: &str) -> Value {
    json!({
        "id": id,
        "title": title,
        "dependsOn": [],
        "role": "worker",
        "paths": ["src/lib.rs"],
        "acceptance": ["ok"],
        "write": false
    })
}

#[allow(clippy::needless_pass_by_value)] // Tests pass temporary JSON fixtures directly.
fn m18_plan(tasks: Value) -> Value {
    json!({
        "planVersion": 1,
        "tasks": tasks,
        "outputs": ["SECRET_PLAN_OUTPUT"],
        "evidence": ["test log"],
        "stop": false
    })
}

#[allow(clippy::needless_pass_by_value)] // Tests pass temporary JSON fixtures directly.
fn m18_create(tasks: Value, input: &Value) -> Value {
    let plan = m18_plan(tasks.clone());
    json!({
        "op": "create",
        "members": [
            {"id": "w1", "agentType": "worker"},
            {"id": "w2", "agentType": "worker"}
        ],
        "tasks": tasks,
        "plan": plan,
        "input": input
    })
}

#[tokio::test]
async fn m18_revisions_are_durable_sanitized_and_recoverable() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "team-m18").unwrap();
    let sink = Arc::new(RunSink::acquire(&dir).unwrap());
    let scheduler = Scheduler::new(Arc::new(FakeBackend::new(vec![])), Limits::default(), None)
        .unwrap()
        .with_sink(sink);
    let input = m18_input("implement");
    let initial_tasks = json!([m18_task("t1", "Task one")]);
    let created = call(
        &scheduler,
        "@coordinator",
        m18_create(initial_tasks, &input),
    )
    .await
    .unwrap();
    assert_eq!(created["planHistory"].as_array().unwrap().len(), 1);
    let revised_tasks = json!([m18_task("t1", "Task one"), m18_task("t2", "Task two")]);
    let revised = call(
        &scheduler,
        "@coordinator",
        json!({
            "op": "revise",
            "plan": m18_plan(revised_tasks),
            "reason": "add follow-up"
        }),
    )
    .await
    .unwrap();
    let history = revised["planHistory"].as_array().unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[1]["added"], json!(["t2"]));
    let entries = wf_store::read_journal(dir.journal_path()).unwrap();
    assert!(journal_team_reads(&entries).len() >= 2);
    let status = team_status(&entries).unwrap().unwrap();
    let public_history = status["planHistory"].as_array().unwrap();
    assert_eq!(public_history.len(), 2);
    assert!(
        public_history
            .iter()
            .all(|entry| entry.get("plan").is_none())
    );
    assert!(!status.to_string().contains("SECRET_PLAN_OUTPUT"));

    let policy = ReusePolicy::from_journal(&entries).unwrap();
    let resumed = Scheduler::new(Arc::new(FakeBackend::new(vec![])), Limits::default(), None)
        .unwrap()
        .with_reuse(policy)
        .unwrap();
    let resumed_board = call(
        &resumed,
        "@coordinator",
        json!({"op": "resumePlan", "input": input.clone()}),
    )
    .await
    .unwrap();
    assert_eq!(resumed_board["planHistory"].as_array().unwrap().len(), 2);
    assert_eq!(
        resumed_board["planHistory"][0]["plan"]["outputs"][0],
        "SECRET_PLAN_OUTPUT"
    );
    let mut mismatch = input;
    mismatch["goal"] = json!("different");
    let error = call(
        &resumed,
        "@coordinator",
        json!({"op": "resumePlan", "input": mismatch}),
    )
    .await
    .unwrap_err();
    assert!(matches!(error, HostError::Catchable(message) if message.contains("hash")));
}

#[tokio::test]
async fn m18_read_only_ceiling_rejects_plan_writes_and_revisions() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "team-m18-ceiling").unwrap();
    let scheduler = Scheduler::new(Arc::new(FakeBackend::new(vec![])), Limits::default(), None)
        .unwrap()
        .with_sink(Arc::new(RunSink::acquire(&dir).unwrap()))
        .with_agent_types(Arc::new(TestTypes), wf_core::SandboxMode::ReadOnly);
    let input = m18_input("implement");
    let mut write_task = m18_task("w1", "Write");
    write_task["write"] = json!(true);
    let error = call(
        &scheduler,
        "@coordinator",
        m18_create(json!([write_task]), &input),
    )
    .await
    .unwrap_err();
    assert!(matches!(error, HostError::Catchable(message) if message.contains("read-only")));

    let created = call(
        &scheduler,
        "@coordinator",
        m18_create(json!([m18_task("t1", "Read")]), &input),
    )
    .await
    .unwrap();
    assert_eq!(created["planHistory"].as_array().unwrap().len(), 1);
    let mut added_write = m18_task("w2", "Write later");
    added_write["write"] = json!(true);
    let tasks = json!([m18_task("t1", "Read"), added_write]);
    let error = call(
        &scheduler,
        "@coordinator",
        json!({"op": "revise", "plan": m18_plan(tasks), "reason": "escalate"}),
    )
    .await
    .unwrap_err();
    assert!(matches!(error, HostError::Catchable(message) if message.contains("read-only")));
}

#[tokio::test]
async fn m18_js_facade_creates_revises_and_resumes_with_matching_input() {
    let root = tempfile::tempdir().unwrap();
    let dir = RunDir::create(root.path(), "team-m18-js").unwrap();
    let scheduler = Scheduler::new(Arc::new(FakeBackend::new(vec![])), Limits::default(), None)
        .unwrap()
        .with_sink(Arc::new(RunSink::acquire(&dir).unwrap()));
    let source = r"
export const meta={name:'m18-js',description:'test'};
const plan={planVersion:1,tasks:[{id:'t1',title:'Task one',dependsOn:[],role:'worker',paths:['src/lib.rs'],acceptance:['ok'],write:false}],outputs:[],evidence:[],stop:false};
if (await team.resumePlan(args) !== null) throw new Error('expected no team');
const t=await team.create({members:[{id:'w1',agentType:'worker'}],tasks:plan.tasks,plan,input:args});
const first=await t.board();
if (first.planHistory.length !== 1 || first.planHistory[0].revision !== 1) throw new Error('bad initial history');
const revisedPlan={planVersion:1,tasks:[...plan.tasks,{id:'t2',title:'Task two',dependsOn:[],role:'worker',paths:['src/lib.rs'],acceptance:['ok'],write:false}],outputs:[],evidence:[],stop:false};
const revised=await t.revise(revisedPlan,'add second');
if (revised.planHistory.length !== 2 || revised.planHistory[1].added[0] !== 't2') throw new Error('bad revision');
return {revisions:revised.planHistory.length,added:revised.planHistory[1].added[0]};
";
    let output = run_workflow(
        RunInput {
            root_identity: None,
            script: parse_script(source).unwrap(),
            args: m18_input("implement"),
            budget_total: None,
            limits: Limits::default(),
        },
        Arc::new(scheduler),
    )
    .await;
    assert_eq!(output.status, RunStatus::Completed, "{output:?}");
    assert_eq!(output.result, json!({"revisions": 2, "added": "t2"}));
    let entries = wf_store::read_journal(dir.journal_path()).unwrap();
    let policy = ReusePolicy::from_journal(&entries).unwrap();
    let resumed = Scheduler::new(Arc::new(FakeBackend::new(vec![])), Limits::default(), None)
        .unwrap()
        .with_reuse(policy)
        .unwrap();
    let resume_source = r"
export const meta={name:'m18-js-resume',description:'test'};
const t=await team.resumePlan(args);
if (t === null) throw new Error('expected recovered team');
const board=await t.board();
if (board.planHistory.length !== 2) throw new Error('bad recovered history');
return {revisions:board.planHistory.length,tasks:board.tasks.length};
";
    let resumed_output = run_workflow(
        RunInput {
            root_identity: None,
            script: parse_script(resume_source).unwrap(),
            args: m18_input("implement"),
            budget_total: None,
            limits: Limits::default(),
        },
        Arc::new(resumed),
    )
    .await;
    assert_eq!(
        resumed_output.status,
        RunStatus::Completed,
        "{resumed_output:?}"
    );
    assert_eq!(resumed_output.result, json!({"revisions": 2, "tasks": 2}));
}
