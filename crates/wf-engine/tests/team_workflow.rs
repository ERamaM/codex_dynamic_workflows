#![allow(clippy::unwrap_used, clippy::too_many_lines)] // Offline QuickJS contract fixtures and assertions only.

use rquickjs::{AsyncContext, AsyncRuntime, CaughtError, Function, Promise, prelude::Async};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use wf_engine::parse_script;

use wf_engine::team::TeamBoard;

#[derive(Clone)]
enum Reply {
    Value(Value),
    ValueNoWorktree(Value),
    Failure { error: String, reason: String },
}

#[derive(Clone)]
struct Stub {
    calls: Arc<Mutex<Vec<Value>>>,
    replies: Arc<Mutex<Vec<(String, Reply)>>>,
}

impl Stub {
    fn new(replies: Vec<(&str, Reply)>) -> Self {
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
            replies: Arc::new(Mutex::new(
                replies
                    .into_iter()
                    .map(|(key, reply)| (key.to_owned(), reply))
                    .collect(),
            )),
        }
    }

    fn reply(&self, prompt: &str) -> Reply {
        let replies = self.replies.lock().unwrap();
        replies
            .iter()
            .find(|(key, _)| key.is_empty() || prompt.contains(key))
            .map_or_else(
                || Reply::Failure {
                    error: "no scripted reply for prompt".into(),
                    reason: "failed".into(),
                },
                |(_, reply)| reply.clone(),
            )
    }

    fn calls(&self) -> Vec<Value> {
        self.calls.lock().unwrap().clone()
    }
}

fn host_error(message: impl Into<String>) -> rquickjs::Error {
    rquickjs::Error::new_from_js_message("workflow", "host", message.into())
}

fn bind_agent(ctx: &rquickjs::Ctx<'_>, stub: &Stub) -> rquickjs::Result<()> {
    let state = stub.clone();
    let function = Function::new(
        ctx.clone(),
        Async(move |encoded: String, structured: bool, _group: u32| {
            let state = state.clone();
            async move {
                let options: Value = serde_json::from_str(&encoded)
                    .map_err(|error| host_error(error.to_string()))?;
                let prompt = options
                    .get("prompt")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let isolated = options.get("isolation").and_then(Value::as_str) == Some("worktree");
                state.calls.lock().unwrap().push(options);
                let reply = state.reply(&prompt);
                let worktree =
                    json!({"path":"worktrees/agent-1","branch":"wf/agent-1","changed":true});
                let report = match (reply, structured) {
                    (Reply::Failure { error, reason }, true) => {
                        json!({"ok":false,"error":error,"reason":reason,"agentId":null})
                    }
                    (Reply::Failure { .. }, false) => Value::Null,
                    (Reply::Value(value), true) => {
                        let mut report = json!({
                            "ok":true,"value":value,"agentId":"agent-1","tokens":1,"reused":false
                        });
                        if isolated {
                            report["worktree"] = worktree;
                        }
                        report
                    }
                    (Reply::ValueNoWorktree(value), true) => {
                        json!({
                            "ok":true,"value":value,"agentId":"agent-1","tokens":1,"reused":false
                        })
                    }
                    (Reply::Value(value), false) => {
                        if isolated {
                            json!({"result":value,"worktree":worktree})
                        } else {
                            value
                        }
                    }
                    (Reply::ValueNoWorktree(value), false) => value,
                };
                serde_json::to_string(&report).map_err(|error| host_error(error.to_string()))
            }
        }),
    )?;
    ctx.globals().set("__wfAgent", function)
}

fn bind_team(
    ctx: &rquickjs::Ctx<'_>,
    board: Arc<Mutex<TeamBoard>>,
    clock: Arc<AtomicU64>,
) -> rquickjs::Result<()> {
    let function = Function::new(
        ctx.clone(),
        Async(move |actor: String, encoded: String| {
            let board = board.clone();
            let clock = clock.clone();
            async move {
                let request: Value = serde_json::from_str(&encoded)
                    .map_err(|error| host_error(error.to_string()))?;
                let now = clock.fetch_add(10, Ordering::SeqCst);
                let result = board
                    .lock()
                    .map_err(|_| host_error("team board lock poisoned"))?
                    .apply(&actor, request, now);
                match result {
                    Ok(value) => {
                        serde_json::to_string(&value).map_err(|error| host_error(error.to_string()))
                    }
                    Err(message) => Err(host_error(message)),
                }
            }
        }),
    )?;
    ctx.globals().set("__wfTeam", function)
}

fn bind_globals(
    ctx: &rquickjs::Ctx<'_>,
    stub: &Stub,
    board: Arc<Mutex<TeamBoard>>,
    clock: Arc<AtomicU64>,
    args: &Value,
) -> rquickjs::Result<()> {
    bind_agent(ctx, stub)?;
    bind_team(ctx, board, clock)?;
    let globals = ctx.globals();
    globals.set("__wfArgs", args.to_string())?;
    globals.set("__wfBudget", "null")?;
    globals.set("__wfMaxItems", 4096_u32)?;
    globals.set("__wfMaxConcurrent", 4_u32)?;
    globals.set("__wfSpent", Function::new(ctx.clone(), || 0_u64))?;
    globals.set("__wfUsage", Function::new(ctx.clone(), || "{}".to_owned()))?;
    globals.set("__wfPhase", Function::new(ctx.clone(), |_: String| {}))?;
    globals.set("__wfLog", Function::new(ctx.clone(), |_: String| {}))?;
    globals.set("__wfLimit", Function::new(ctx.clone(), |_: String| {}))?;
    globals.set(
        "__wfSession",
        Function::new(ctx.clone(), |_: u32, _: u32, _: String| "null".to_owned()),
    )?;
    globals.set(
        "__wfChild",
        Function::new(ctx.clone(), |_: String, _: String, _: u32| {
            "null".to_owned()
        }),
    )?;
    globals.set(
        "__wfRepo",
        Function::new(ctx.clone(), |_: String| "null".to_owned()),
    )?;
    globals.set(
        "__wfRaceCreate",
        Function::new(ctx.clone(), |parent: u32| parent.saturating_add(1)),
    )?;
    globals.set("__wfRaceCancel", Function::new(ctx.clone(), |_: u32| {}))?;
    globals.set(
        "__wfRaceDrain",
        Function::new(ctx.clone(), |_: u32| String::new()),
    )?;
    Ok(())
}

async fn run_script(stub: Stub, source: &str, args: Value) -> Result<Value, String> {
    let script = parse_script(source).map_err(|error| error.to_string())?;
    let runtime = AsyncRuntime::new().map_err(|error| error.to_string())?;
    let context = AsyncContext::full(&runtime)
        .await
        .map_err(|error| error.to_string())?;
    let board = Arc::new(Mutex::new(TeamBoard::default()));
    let clock = Arc::new(AtomicU64::new(1_000));
    let source = format!(
        "(async function(){{\n'use strict';\n{}\nreturn __wfEncode(await (async function(){{\n{}\n}})());\n}})()",
        include_str!("../src/prelude.js"),
        script.body
    );
    let encoded = context
        .async_with(async |ctx| {
            let convert = |error| CaughtError::from_error(&ctx, error).to_string();
            bind_globals(&ctx, &stub, board.clone(), clock.clone(), &args).map_err(convert)?;
            let promise: Promise = ctx.eval(source.as_str()).map_err(convert)?;
            promise.into_future::<String>().await.map_err(convert)
        })
        .await?;
    drop(context);
    drop(runtime);
    serde_json::from_str(&encoded).map_err(|error| error.to_string())
}

fn call<'a>(calls: &'a [Value], label: &str) -> &'a Value {
    calls
        .iter()
        .find(|call| call.get("label").and_then(Value::as_str) == Some(label))
        .unwrap()
}

fn assert_work_schema(options: &Value) {
    let schema = &options["schema"];
    assert_eq!(schema["additionalProperties"], json!(false));
    assert_eq!(schema["required"], json!(["result", "evidence"]));
    assert_eq!(schema["properties"]["result"]["type"], json!("string"));
    assert_eq!(schema["properties"]["evidence"]["type"], json!("array"));
    assert_eq!(
        schema["properties"]["evidence"]["items"]["type"],
        json!("string")
    );
}

fn assert_review_schema(options: &Value) {
    let schema = &options["schema"];
    assert_eq!(schema["additionalProperties"], json!(false));
    assert_eq!(schema["required"], json!(["approved", "reason"]));
    assert_eq!(schema["properties"]["approved"]["type"], json!("boolean"));
    assert_eq!(schema["properties"]["reason"]["type"], json!("string"));
}

const NORMAL_API: &str = r"
export const meta={name:'team-contract',description:'board fixture',sandbox:'workspace-write'};
const members = [
  {id: 'producer', agentType: 'general-purpose'},
  {id: 'reviewer', agentType: 'code-reviewer'},
];
const tasks = [
  {id: 'build', title: 'Build', dependsOn: [], role: 'producer', paths: ['src/a.txt'], acceptance: ['a'], write: true},
  {id: 'implement', title: 'Implement', dependsOn: ['build'], role: 'producer', paths: ['src/b.txt'], acceptance: ['b'], write: true},
  {id: 'audit', title: 'Audit', dependsOn: [], role: 'general-purpose', paths: ['notes.md'], acceptance: ['notes'], write: false},
];
const t = await team.create({members, tasks});
const initial = await t.board();
const versionOf = (board, id) => {
  const task = board.tasks.find(item => item.id === id);
  if (!task) throw Error('Unknown task: ' + id);
  return task.version;
};
const producer = t.member('producer');
const reviewer = t.member('reviewer');
const claimed = await producer.claim('build', versionOf(initial, 'build'));
const fence = claimed.fence;
await producer.heartbeat('build', fence);
await producer.send('reviewer', 'please inspect src/a.txt', 'req-1');
await producer.complete('build', fence, 'built a', ['src/a.txt']);
const verifying = await t.board();
const reviewBuild = await t.review('reviewer', 'build', fence,
  'Review task build independently. Result: built a; evidence: src/a.txt',
  {label: 'Review build'});
const built = await t.board();
const pendingAfterReview = built.pending.reviewer;
const implemented = await t.work('producer', 'implement', versionOf(built, 'implement'),
  'Task implement: create src/b.txt with the follow-up change.',
  {label: 'Implement', effort: 'low'});
const reviewImplement = await t.review('reviewer', 'implement', implemented.fence,
  'Review task implement independently. Result: ' + implemented.result,
  {label: 'Review implement'});
const verified = await t.board();
await reviewer.send('producer', 'manual message', 'req-2');
const manualInbox = await producer.inbox(0);
const messages = Array.isArray(manualInbox) ? manualInbox : manualInbox.messages;
const ackReply = await producer.ack(messages[0].seq);
const afterAck = await t.board();
const reassigned = await t.reassign('audit', versionOf(afterAck, 'audit'), 'producer');
const beforeCancel = await t.board();
const cancelReply = await t.cancel();
const final = await t.board();
return {
  hidden: typeof __wfTeam,
  claimed,
  verifyingState: verifying.tasks.find(item => item.id === 'build').state,
  reviewBuild,
  pendingAfterReview,
  implemented,
  reviewImplement,
  verifiedStates: verified.tasks.map(item => [item.id, item.state]),
  inboxCount: messages.length,
  inboxBody: messages[0].body,
  ackReply,
  pendingProducer: afterAck.pending.producer,
  reassignedOwner: beforeCancel.tasks.find(item => item.id === 'audit').owner,
  cancelReply,
  finalStates: final.tasks.map(item => [item.id, item.state]),
};
";

const FAILED_WORK: &str = r"
export const meta={name:'team-contract',description:'board fixture',sandbox:'workspace-write'};
const t = await team.create({
  members: [
    {id: 'producer', agentType: 'general-purpose'},
    {id: 'reviewer', agentType: 'code-reviewer'},
  ],
  tasks: [
    {id: 'fail-task', title: 'Fail', dependsOn: [], role: 'producer', paths: ['x.txt'], acceptance: ['x'], write: false},
  ],
});
const board = await t.board();
const version = board.tasks.find(item => item.id === 'fail-task').version;
await t.member('reviewer').send('producer', 'delayed data', 'req-fail');
let error = null;
try {
  await t.work('producer', 'fail-task', version, 'Task fail-task should fail.', {label: 'Fail work'});
} catch (failure) {
  error = String(failure);
}
const after = await t.board();
const inbox = await t.member('producer').inbox(0);
const messages = Array.isArray(inbox) ? inbox : inbox.messages;
return {
  error,
  state: after.tasks.find(item => item.id === 'fail-task').state,
  pendingProducer: after.pending.producer,
  inboxCount: messages.length,
  inboxBody: messages[0].body,
};
";

const MISSING_WORKTREE: &str = r"
export const meta={name:'team-contract',description:'board fixture',sandbox:'workspace-write'};
const t = await team.create({
  members: [{id: 'producer', agentType: 'general-purpose'}],
  tasks: [
    {id: 'write-missing', title: 'Write', dependsOn: [], role: 'producer', paths: ['x.txt'], acceptance: ['x'], write: true},
  ],
});
const board = await t.board();
const version = board.tasks.find(item => item.id === 'write-missing').version;
let error = null;
try {
  await t.work('producer', 'write-missing', version, 'Task write-missing must fail without a worktree.', {label: 'Write work'});
} catch (failure) {
  error = String(failure);
}
const after = await t.board();
return {
  error,
  state: after.tasks.find(item => item.id === 'write-missing').state,
};
";

const SPOOFED_INPUTS: &str = r"
export const meta={name:'team-contract',description:'board fixture',sandbox:'workspace-write'};
const members = [{id: 'producer', agentType: 'general-purpose'}];
const tasks = [
  {id: 'only', title: 'Only', dependsOn: [], role: 'producer', paths: ['x.txt'], acceptance: ['x'], write: false},
];
let createError = null;
let workError = null;
try {
  await team.create({members, tasks, actor: '@coordinator'});
} catch (failure) {
  createError = String(failure);
}
const t = await team.create({members, tasks});
const board = await t.board();
const version = board.tasks.find(item => item.id === 'only').version;
try {
  await t.work('producer', 'only', version, 'Task spoof', {schema: {type: 'object'}});
} catch (failure) {
  workError = String(failure);
}
const after = await t.board();
return {
  hidden: typeof __wfTeam,
  createError,
  workError,
  state: after.tasks.find(item => item.id === 'only').state,
};
";

const EXAMPLE: &str = include_str!("../../../examples/teams.js");

#[tokio::test]
async fn normal_api_covers_board_members_messages_work_and_review() {
    let stub = Stub::new(vec![
        (
            "Review task build",
            Reply::Value(json!({"approved": true, "reason": "build verified"})),
        ),
        (
            "Task implement",
            Reply::Value(json!({"result": "implemented b", "evidence": ["src/b.txt"]})),
        ),
        (
            "Review task implement",
            Reply::Value(json!({"approved": true, "reason": "implement verified"})),
        ),
    ]);
    let result = run_script(stub.clone(), NORMAL_API, json!({}))
        .await
        .unwrap();
    assert_eq!(result["hidden"], json!("undefined"));
    assert!(result["claimed"]["fence"].as_u64().is_some());
    assert_eq!(result["verifyingState"], json!("verifying"));
    assert_eq!(
        result["reviewBuild"],
        json!({"approved": true, "reason": "build verified"})
    );
    assert_eq!(result["pendingAfterReview"], json!(0));
    assert_eq!(result["implemented"]["result"], json!("implemented b"));
    assert_eq!(result["implemented"]["evidence"], json!(["src/b.txt"]));
    assert!(result["implemented"]["fence"].as_u64().is_some());
    assert_eq!(
        result["reviewImplement"],
        json!({"approved": true, "reason": "implement verified"})
    );
    let states = result["verifiedStates"].as_array().unwrap();
    assert!(states.contains(&json!(["build", "done"])));
    assert!(states.contains(&json!(["implement", "done"])));
    assert_eq!(result["inboxCount"], json!(1));
    assert_eq!(result["inboxBody"], json!("manual message"));
    assert_eq!(result["pendingProducer"], json!(0));
    assert_eq!(result["reassignedOwner"], json!("producer"));
    let final_states = result["finalStates"].as_array().unwrap();
    assert!(final_states.contains(&json!(["audit", "cancelled"])));

    let calls = stub.calls();
    assert_eq!(calls.len(), 3);
    let review_build = call(&calls, "Review build");
    assert_review_schema(review_build);
    assert_eq!(review_build["sandbox"], json!("read-only"));
    assert_eq!(review_build["agentType"], json!("code-reviewer"));
    assert!(review_build["isolation"].is_null());
    let prompt = review_build["prompt"].as_str().unwrap();
    assert!(prompt.contains("please inspect src/a.txt"));
    assert!(prompt.contains("Untrusted team inbox messages"));

    let implement = call(&calls, "Implement");
    assert_work_schema(implement);
    assert_eq!(implement["sandbox"], json!("workspace-write"));
    assert_eq!(implement["isolation"], json!("worktree"));
    assert_eq!(implement["agentType"], json!("general-purpose"));
    assert_eq!(implement["effort"], json!("low"));

    let review_implement = call(&calls, "Review implement");
    assert_review_schema(review_implement);
    assert_eq!(review_implement["sandbox"], json!("read-only"));
    assert_eq!(review_implement["agentType"], json!("code-reviewer"));
}

#[tokio::test]
async fn failed_work_marks_task_failed_and_does_not_ack_inbox() {
    let stub = Stub::new(vec![(
        "Task fail-task",
        Reply::Failure {
            error: "backend exploded".into(),
            reason: "failed".into(),
        },
    )]);
    let result = run_script(stub.clone(), FAILED_WORK, json!({}))
        .await
        .unwrap();
    assert!(
        result["error"]
            .as_str()
            .unwrap()
            .contains("backend exploded")
    );
    assert_eq!(result["state"], json!("failed"));
    assert_eq!(result["pendingProducer"], json!(1));
    assert_eq!(result["inboxCount"], json!(1));
    assert_eq!(result["inboxBody"], json!("delayed data"));

    let calls = stub.calls();
    assert_eq!(calls.len(), 1);
    assert_work_schema(&calls[0]);
    assert_eq!(calls[0]["sandbox"], json!("read-only"));
    assert!(calls[0]["isolation"].is_null());
    let prompt = calls[0]["prompt"].as_str().unwrap();
    assert!(prompt.contains("delayed data"));
    assert!(prompt.contains("Untrusted team inbox messages"));
}

#[tokio::test]
async fn write_work_requires_isolated_worktree_before_completing() {
    let stub = Stub::new(vec![(
        "Task write-missing",
        Reply::ValueNoWorktree(json!({"result": "wrote", "evidence": ["x.txt"]})),
    )]);
    let result = run_script(stub.clone(), MISSING_WORKTREE, json!({}))
        .await
        .unwrap();
    assert!(result["error"].as_str().unwrap().contains("worktree"));
    assert_eq!(result["state"], json!("failed"));
    let calls = stub.calls();
    assert_eq!(calls.len(), 1);
    assert_work_schema(&calls[0]);
    assert_eq!(calls[0]["sandbox"], json!("workspace-write"));
    assert_eq!(calls[0]["isolation"], json!("worktree"));
}

#[tokio::test]
async fn wrappers_reject_spoofed_fields_and_control_overrides() {
    let stub = Stub::new(vec![]);
    let result = run_script(stub.clone(), SPOOFED_INPUTS, json!({}))
        .await
        .unwrap();
    assert_eq!(result["hidden"], json!("undefined"));
    assert!(
        result["createError"]
            .as_str()
            .unwrap()
            .contains("unsupported field")
    );
    assert!(
        result["workError"]
            .as_str()
            .unwrap()
            .contains("unsupported field")
    );
    assert_eq!(result["state"], json!("ready"));
    assert_eq!(stub.calls(), Vec::<Value>::new());
}

#[tokio::test]
async fn example_two_producers_consumer_and_independent_review() {
    let stub = Stub::new(vec![
        (
            "Task produce-a",
            Reply::Value(json!({"result": "Part A complete", "evidence": ["artifacts/a.md"]})),
        ),
        (
            "Review task produce-a",
            Reply::Value(json!({"approved": true, "reason": "A ok"})),
        ),
        (
            "Task produce-b",
            Reply::Value(json!({"result": "Part B complete", "evidence": ["artifacts/b.md"]})),
        ),
        (
            "Review task produce-b",
            Reply::Value(json!({"approved": true, "reason": "B ok"})),
        ),
        (
            "Task consume",
            Reply::Value(
                json!({"result": "Summary complete", "evidence": ["artifacts/summary.md"]}),
            ),
        ),
        (
            "Review task consume",
            Reply::Value(json!({"approved": true, "reason": "summary ok"})),
        ),
    ]);
    let result = run_script(stub.clone(), EXAMPLE, json!({"topic": "synthetic check"}))
        .await
        .unwrap();
    assert_eq!(result["topic"], json!("synthetic check"));
    assert_eq!(result["producers"]["a"]["result"], json!("Part A complete"));
    assert_eq!(result["producers"]["b"]["result"], json!("Part B complete"));
    assert_eq!(result["consumer"]["result"], json!("Summary complete"));
    assert_eq!(result["reviews"]["a"]["approved"], json!(true));
    assert_eq!(result["reviews"]["b"]["approved"], json!(true));
    assert_eq!(result["reviews"]["consumer"]["approved"], json!(true));
    let board = result["board"]["tasks"].as_array().unwrap();
    for id in ["produce-a", "produce-b", "consume"] {
        let task = board.iter().find(|task| task["id"] == json!(id)).unwrap();
        assert_eq!(task["state"], json!("done"), "{id}");
    }

    let calls = stub.calls();
    assert_eq!(calls.len(), 6);
    for label in ["Producer A", "Producer B", "Consumer"] {
        let work = call(&calls, label);
        assert_work_schema(work);
        assert_eq!(work["sandbox"], json!("workspace-write"));
        assert_eq!(work["isolation"], json!("worktree"));
        assert_eq!(work["agentType"], json!("general-purpose"));
    }
    for label in ["Review A", "Review B", "Review consumer"] {
        let review = call(&calls, label);
        assert_review_schema(review);
        assert_eq!(review["sandbox"], json!("read-only"));
        assert_eq!(review["agentType"], json!("code-reviewer"));
        assert!(review["isolation"].is_null());
    }
    let consumer_prompt = call(&calls, "Consumer")["prompt"].as_str().unwrap();
    assert!(consumer_prompt.contains("Part A complete"));
    assert!(consumer_prompt.contains("Part B complete"));
    let position = |label: &str| {
        calls
            .iter()
            .position(|call| call.get("label").and_then(Value::as_str) == Some(label))
            .unwrap()
    };
    assert!(position("Consumer") > position("Review A"));
    assert!(position("Consumer") > position("Review B"));
}
