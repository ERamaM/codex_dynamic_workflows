//! Shared real team board fixtures for M17 UI, host and staging tests.
#![allow(dead_code)] // Each test target builds only the fixture helpers it uses.
use serde_json::{Value, json};
use std::collections::BTreeSet;
use wf_core::HostRead;
use wf_engine::team::{COORDINATOR, TeamBoard};
use wf_store::{Journal, JournalEntry, RunDir};

#[derive(Debug, Clone)]
pub(super) struct MemberSpec {
    pub(super) id: String,
    pub(super) agent_type: String,
}

impl MemberSpec {
    #[must_use]
    pub(super) fn new(id: &str, agent_type: &str) -> Self {
        Self {
            id: id.to_owned(),
            agent_type: agent_type.to_owned(),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct TaskSpec {
    pub(super) id: String,
    pub(super) owner: String,
    pub(super) agent_id: Option<String>,
    pub(super) paths: Vec<String>,
    pub(super) depends_on: Vec<String>,
    pub(super) role: String,
    pub(super) write: bool,
    pub(super) priority: i32,
}

impl TaskSpec {
    #[must_use]
    pub(super) fn new(id: &str, owner: &str, paths: &[&str]) -> Self {
        Self {
            id: id.to_owned(),
            owner: owner.to_owned(),
            agent_id: None,
            paths: paths.iter().map(|path| (*path).to_owned()).collect(),
            depends_on: Vec::new(),
            role: "worker".into(),
            write: true,
            priority: 0,
        }
    }

    #[must_use]
    pub(super) fn agent_id(mut self, agent_id: &str) -> Self {
        self.agent_id = Some(agent_id.to_owned());
        self
    }

    #[must_use]
    pub(super) fn depends_on(mut self, depends_on: &[&str]) -> Self {
        self.depends_on = depends_on.iter().map(|dep| (*dep).to_owned()).collect();
        self
    }
}

#[derive(Debug, Clone)]
pub(super) struct MessageSpec {
    pub(super) from: String,
    pub(super) to: String,
    pub(super) body: String,
    pub(super) request_id: String,
}

impl MessageSpec {
    #[must_use]
    pub(super) fn new(from: &str, to: &str, body: &str, request_id: &str) -> Self {
        Self {
            from: from.to_owned(),
            to: to.to_owned(),
            body: body.to_owned(),
            request_id: request_id.to_owned(),
        }
    }
}

#[derive(Debug)]
pub(super) struct BuiltTeam {
    pub(super) board: TeamBoard,
    pub(super) plan: Value,
    pub(super) read: HostRead,
}

/// Build a real board by applying create, claim, complete, verify and send,
/// then encode it with the production snapshot serializer.
///
/// # Errors
///
/// Returns an error if the fixture tasks cannot be created or completed.
pub(super) fn build_team(
    members: &[MemberSpec],
    tasks: &[TaskSpec],
    messages: &[MessageSpec],
) -> Result<BuiltTeam, String> {
    let plan = plan(members, tasks);
    let mut board = TeamBoard::default();
    board.apply(COORDINATOR, plan.clone(), 0)?;
    let mut now = 0_u64;
    let mut done = BTreeSet::new();
    while done.len() < tasks.len() {
        let Some(task) = tasks.iter().find(|task| {
            !done.contains(&task.id)
                && task
                    .depends_on
                    .iter()
                    .all(|dependency| done.contains(dependency))
        }) else {
            return Err("fixture tasks contain unsatisfied dependencies".into());
        };
        finish_task(&mut board, members, task, &mut now)?;
        done.insert(task.id.clone());
    }
    for message in messages {
        send_message(&mut board, message, &mut now)?;
    }
    let read = wf_engine::team_snapshot(&board, &plan)?;
    Ok(BuiltTeam { board, plan, read })
}

fn plan(members: &[MemberSpec], tasks: &[TaskSpec]) -> Value {
    let members: Vec<Value> = members
        .iter()
        .map(|member| json!({"id": member.id, "agentType": member.agent_type}))
        .collect();
    let tasks: Vec<Value> = tasks
        .iter()
        .map(|task| {
            let id = &task.id;
            json!({
                "id": task.id,
                "title": format!("Task {id}"),
                "dependsOn": task.depends_on,
                "role": task.role,
                "paths": task.paths,
                "acceptance": ["verified"],
                "write": task.write,
                "priority": task.priority
            })
        })
        .collect();
    json!({"op": "create", "members": members, "tasks": tasks})
}

fn finish_task(
    board: &mut TeamBoard,
    members: &[MemberSpec],
    task: &TaskSpec,
    now: &mut u64,
) -> Result<(), String> {
    *now = now.saturating_add(1);
    let version = task_version(board, &task.id, *now)?;
    let claimed = board.apply(
        &task.owner,
        json!({"op": "claim", "taskId": task.id, "version": version}),
        *now,
    )?;
    let fence = field_u64(&claimed, "fence")?;
    *now = now.saturating_add(1);
    let mut complete = json!({
        "op": "complete",
        "taskId": task.id,
        "fence": fence,
        "result": "ok",
        "evidence": ["test log"]
    });
    if let Some(agent_id) = &task.agent_id {
        complete["agentId"] = json!(agent_id);
    }
    let completed = board.apply(&task.owner, complete, *now)?;
    let verify_fence = field_u64(&completed, "fence")?;
    let task_id = &task.id;
    let verifier = members
        .iter()
        .find(|member| member.id != task.owner)
        .ok_or_else(|| format!("task {task_id} needs a distinct verifier member"))?;
    *now = now.saturating_add(1);
    board.apply(
        &verifier.id,
        json!({
            "op": "verify",
            "taskId": task.id,
            "fence": verify_fence,
            "approved": true,
            "reason": "verified"
        }),
        *now,
    )?;
    Ok(())
}

fn task_version(board: &mut TeamBoard, task_id: &str, now: u64) -> Result<u64, String> {
    let public = board.apply(COORDINATOR, json!({"op": "board"}), now)?;
    let task = public["tasks"]
        .as_array()
        .and_then(|tasks| tasks.iter().find(|task| task["id"] == task_id))
        .ok_or_else(|| format!("fixture task {task_id} is missing from the board"))?;
    field_u64(task, "version")
}

fn field_u64(value: &Value, field: &str) -> Result<u64, String> {
    value
        .get(field)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("fixture board response has no {field}"))
}

fn send_message(board: &mut TeamBoard, message: &MessageSpec, now: &mut u64) -> Result<(), String> {
    *now = now.saturating_add(1);
    board.apply(
        &message.from,
        json!({
            "op": "send",
            "to": message.to,
            "body": message.body,
            "requestId": message.request_id
        }),
        *now,
    )?;
    Ok(())
}

/// Re-encode a built board after mutating its serialized form.
///
/// # Errors
///
/// Returns an error if the mutated board cannot be deserialized or serialized.
pub(super) fn encode_mutated<F>(built: &BuiltTeam, mutate: F) -> Result<HostRead, String>
where
    F: FnOnce(&mut Value),
{
    let mut value = serde_json::to_value(&built.board).map_err(|error| error.to_string())?;
    mutate(&mut value);
    let board: TeamBoard = serde_json::from_value(value).map_err(|error| error.to_string())?;
    wf_engine::team_snapshot(&board, &built.plan)
}

/// Append a checked team snapshot read to the run journal.
///
/// # Errors
///
/// Returns an error if the journal cannot be opened or appended.
pub(super) fn append_snapshot(dir: &RunDir, seq: u64, read: HostRead) -> Result<(), String> {
    let mut journal = Journal::open(dir.journal_path()).map_err(|error| error.to_string())?;
    journal
        .append(&JournalEntry::HostRead { seq, read })
        .map_err(|error| error.to_string())?;
    Ok(())
}
