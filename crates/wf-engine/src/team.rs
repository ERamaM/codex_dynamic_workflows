//! Pure shared team board for M17: plans, leases, verification and messages.
//!
//! The board is deterministic: all time comes from the host-provided monotonic
//! `now_ms`, and the host resolves every actor before calling `apply`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Reserved host actor allowed to create and coordinate a team.
pub const COORDINATOR: &str = "@coordinator";
/// Lease duration in host milliseconds.
pub const LEASE_TTL_MS: u64 = 30_000;
/// Maximum UTF-8 byte length of a team message body.
pub const MAX_MESSAGE_BYTES: usize = 8 * 1024;
/// Maximum unacknowledged messages per recipient.
pub const MAX_PENDING_PER_MEMBER: usize = 256;
/// Supported declarative plan format version.
pub const PLAN_VERSION: u64 = 1;
/// Maximum number of accepted plan versions including the initial one.
pub const MAX_PLAN_REVISIONS: usize = 4;

const MAX_MEMBERS: usize = 1024;
const MAX_TASKS: usize = 4096;
const MAX_MESSAGES: usize = 8192;
const MAX_EVIDENCE: usize = 256;
const MAX_REASON_HISTORY: usize = 32;
const MAX_RESULT_BYTES: usize = 1024 * 1024;
const MAX_EVIDENCE_ITEM_BYTES: usize = 16 * 1024;
const MAX_REASON_BYTES: usize = 16 * 1024;
const MAX_ID_BYTES: usize = 128;
const MAX_TITLE_BYTES: usize = 4096;
const MAX_PATH_BYTES: usize = 4096;
const MAX_PATHS: usize = 256;
const MAX_ACCEPTANCE: usize = 256;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TeamBoard {
    #[serde(default)]
    created: bool,
    #[serde(default)]
    members: Vec<Member>,
    #[serde(default)]
    tasks: Vec<Task>,
    #[serde(default)]
    messages: Vec<Message>,
    #[serde(default)]
    next_seq: u64,
    #[serde(default)]
    next_fence: u64,
    #[serde(default)]
    clock_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plan_input: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    plan_history: Vec<PlanRevision>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct PlanRevision {
    revision: u64,
    input_hash: String,
    plan: Value,
    reason: String,
    added: Vec<String>,
    removed: Vec<String>,
    changed: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Member {
    id: String,
    agent_type: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
enum TaskState {
    #[default]
    Blocked,
    Ready,
    Claimed,
    Running,
    Verifying,
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Task {
    id: String,
    title: String,
    depends_on: Vec<String>,
    role: String,
    paths: Vec<String>,
    acceptance: Vec<String>,
    write: bool,
    priority: i32,
    state: TaskState,
    version: u64,
    owner: Option<String>,
    fence: u64,
    attempt: u32,
    #[serde(default)]
    agent_id: Option<String>,
    result: Option<String>,
    evidence: Vec<String>,
    reason: Option<String>,
    reasons: Vec<String>,
    orphan: bool,
    lease_expires_ms: Option<u64>,
    #[serde(default)]
    verification_failures: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Message {
    id: String,
    from: String,
    to: String,
    body: String,
    seq: u64,
    request_id: String,
    acked: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct MemberInput {
    id: String,
    agent_type: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct TaskInput {
    id: String,
    title: String,
    depends_on: Vec<String>,
    role: String,
    paths: Vec<String>,
    acceptance: Vec<String>,
    write: bool,
    #[serde(default)]
    priority: i32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct PlanDocument {
    plan_version: u64,
    tasks: Vec<TaskInput>,
    outputs: Vec<String>,
    evidence: Vec<String>,
    #[serde(rename = "stop")]
    _stop: bool,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
enum Request {
    Create {
        members: Vec<MemberInput>,
        tasks: Vec<TaskInput>,
        #[serde(default)]
        plan: Option<Value>,
        #[serde(default)]
        input: Option<Value>,
    },
    ResumePlan {
        input: Value,
    },
    Revise {
        plan: Value,
        reason: String,
    },
    Board,
    Claim {
        #[serde(rename = "taskId")]
        task_id: String,
        version: u64,
    },
    Heartbeat {
        #[serde(rename = "taskId")]
        task_id: String,
        fence: u64,
    },
    Release {
        #[serde(rename = "taskId")]
        task_id: String,
        fence: u64,
    },
    Complete {
        #[serde(rename = "taskId")]
        task_id: String,
        fence: u64,
        result: String,
        evidence: Vec<String>,
        #[serde(rename = "agentId", default)]
        agent_id: Option<String>,
    },
    Fail {
        #[serde(rename = "taskId")]
        task_id: String,
        fence: u64,
        reason: String,
    },
    Verify {
        #[serde(rename = "taskId")]
        task_id: String,
        fence: u64,
        approved: bool,
        reason: String,
    },
    Cancel {
        #[serde(rename = "taskId", default)]
        task_id: Option<String>,
    },
    Reassign {
        #[serde(rename = "taskId")]
        task_id: String,
        version: u64,
        #[serde(rename = "memberId")]
        member_id: String,
    },
    Send {
        to: String,
        body: String,
        #[serde(rename = "requestId")]
        request_id: String,
    },
    Inbox {
        #[serde(default)]
        after: u64,
    },
    Ack {
        seq: u64,
    },
}

impl TeamBoard {
    /// Apply one host-authenticated board request at host monotonic time `now_ms`.
    ///
    /// # Errors
    ///
    /// Returns a descriptive error when the schema is invalid, the actor or
    /// fence is stale, a dependency/role/write conflict blocks the action, or
    /// a message limit would be exceeded.
    pub fn apply(&mut self, actor: &str, request: Value, now_ms: u64) -> Result<Value, String> {
        let request: Request = serde_json::from_value(request)
            .map_err(|error| format!("invalid team request: {error}"))?;
        if matches!(&request, Request::Create { .. }) {
            if let Request::Create {
                members,
                tasks,
                plan,
                input,
            } = request
            {
                if self.created {
                    return Err("team already created".to_string());
                }
                if actor != COORDINATOR {
                    return Err("coordinator only".to_string());
                }
                return self.create(&members, &tasks, plan.as_ref(), input.as_ref(), now_ms);
            }
            return Err("invalid create request".to_string());
        }
        if !self.created {
            return match request {
                Request::Board => Ok(self.public_board()),
                Request::ResumePlan { .. } => Ok(Value::Null),
                _ => Err("team not created".to_string()),
            };
        }
        self.clock_ms = self.clock_ms.max(now_ms);
        let now = self.clock_ms;
        self.expire_leases(now);
        match request {
            Request::Create { .. } => Err("team already created".to_string()),
            Request::ResumePlan { input } => self.handle_resume_plan(actor, &input),
            Request::Revise { plan, reason } => self.handle_revise(actor, &plan, &reason),
            Request::Board => {
                self.require_known(actor)?;
                Ok(self.public_board())
            }
            Request::Claim { task_id, version } => self.handle_claim(actor, &task_id, version, now),
            Request::Heartbeat { task_id, fence } => {
                self.handle_heartbeat(actor, &task_id, fence, now)
            }
            Request::Release { task_id, fence } => self.handle_release(actor, &task_id, fence),
            Request::Complete {
                task_id,
                fence,
                result,
                evidence,
                agent_id,
            } => self.handle_complete(actor, &task_id, fence, result, evidence, agent_id),
            Request::Fail {
                task_id,
                fence,
                reason,
            } => self.handle_fail(actor, &task_id, fence, reason),
            Request::Verify {
                task_id,
                fence,
                approved,
                reason,
            } => self.handle_verify(actor, &task_id, fence, approved, reason),
            Request::Cancel { task_id } => self.handle_cancel(actor, task_id.as_deref()),
            Request::Reassign {
                task_id,
                version,
                member_id,
            } => self.handle_reassign(actor, &task_id, version, &member_id, now),
            Request::Send {
                to,
                body,
                request_id,
            } => self.handle_send(actor, &to, body, &request_id),
            Request::Inbox { after } => self.handle_inbox(actor, after),
            Request::Ack { seq } => self.handle_ack(actor, seq),
        }
    }

    /// Return the host-private board view for JS callers, including full plan history.
    /// Message bodies and internal leases are never included.
    #[must_use]
    pub fn public_board(&self) -> Value {
        let mut sorted: Vec<&Task> = self.tasks.iter().collect();
        sorted.sort_by(|left, right| {
            right
                .priority
                .cmp(&left.priority)
                .then_with(|| left.id.cmp(&right.id))
        });
        let tasks: Vec<Value> = sorted.iter().map(|task| public_task(task)).collect();
        let members: Vec<Value> = self.members.iter().map(public_member).collect();
        let mut pending = BTreeMap::new();
        for member in &self.members {
            pending.insert(member.id.clone(), self.pending_for(&member.id));
        }
        let mut board = json!({"tasks": tasks, "members": members, "pending": pending});
        if self.created
            && let Some(object) = board.as_object_mut()
        {
            let history: Vec<Value> = self.plan_history.iter().map(public_revision).collect();
            object.insert("planHistory".to_string(), Value::Array(history));
        }
        board
    }

    /// Return the public M15 summary: plan history keeps metadata but not full plans.
    #[must_use]
    pub fn summary_board(&self) -> Value {
        let mut board = self.public_board();
        if let Some(history) = board.get_mut("planHistory").and_then(Value::as_array_mut) {
            for entry in history {
                if let Some(object) = entry.as_object_mut() {
                    object.remove("plan");
                }
            }
        }
        board
    }

    /// Validate plan history invariants after loading a persisted board.
    ///
    /// # Errors
    ///
    /// Rejects unsupported versions, invalid hashes, broken revision ordering or
    /// a latest plan that no longer matches the persisted task definitions.
    pub(crate) fn validate_persisted(&self) -> Result<(), String> {
        if self.plan_history.is_empty() {
            if self.plan_input.is_some() {
                return Err("invalid team plan state: input without history".into());
            }
            return Ok(());
        }
        if self.plan_history.len() > MAX_PLAN_REVISIONS {
            return Err("invalid team plan history: too many revisions".into());
        }
        let input = self
            .plan_input
            .as_ref()
            .ok_or("invalid team plan state: missing input")?;
        validate_plan_input(input)?;
        for (index, revision) in self.plan_history.iter().enumerate() {
            let expected = u64::try_from(index)
                .map_err(|_| "invalid team plan revision".to_string())?
                .saturating_add(1);
            if revision.revision != expected {
                return Err("invalid team plan history: non-sequential revision".into());
            }
            if !valid_hash(&revision.input_hash) {
                return Err("invalid team plan history: bad input hash".into());
            }
            if index == 0 {
                if revision.revision != 1 {
                    return Err("invalid team plan history: missing initial revision".into());
                }
            } else if let Some(previous) =
                index.checked_sub(1).and_then(|i| self.plan_history.get(i))
                && previous.input_hash != revision.input_hash
            {
                return Err("invalid team plan history: input hash changed".into());
            }
            let document = validate_plan_document(&revision.plan)?;
            validate_task_scope(&document.tasks, input)?;
            validate_read_only_mode(&document.tasks, input)?;
        }
        let last = self
            .plan_history
            .last()
            .ok_or("invalid team plan history")?;
        let document = validate_plan_document(&last.plan)?;
        validate_tasks(&self.members, &document.tasks)?;
        if document.tasks.len() != self.tasks.len()
            || !document
                .tasks
                .iter()
                .zip(&self.tasks)
                .all(|(input, task)| task_matches_input(task, input))
        {
            return Err("invalid team plan history: latest plan does not match tasks".into());
        }
        Ok(())
    }

    /// Recover after restart: expire every prior lease and quarantine orphan writes.
    ///
    /// Read-only tasks return to the ready pool. Write tasks that were in flight
    /// stay blocked until the coordinator explicitly reassigns them. Messages,
    /// sequence cursors, IDs and attempt counters are preserved.
    pub fn recover(&mut self) {
        if !self.created {
            return;
        }
        self.clock_ms = 0;
        let active: Vec<usize> = self
            .tasks
            .iter()
            .enumerate()
            .filter(|(_, task)| matches!(task.state, TaskState::Claimed | TaskState::Running))
            .map(|(index, _)| index)
            .collect();
        for index in active {
            let fence = self.bump_fence();
            let Some(task) = self.tasks.get_mut(index) else {
                continue;
            };
            let write = task.write;
            task.version = task.version.saturating_add(1);
            task.fence = fence;
            task.owner = None;
            task.lease_expires_ms = None;
            task.state = TaskState::Blocked;
            task.orphan = write;
        }
        self.recompute_states();
    }

    fn create(
        &mut self,
        members: &[MemberInput],
        task_inputs: &[TaskInput],
        plan: Option<&Value>,
        input: Option<&Value>,
        now_ms: u64,
    ) -> Result<Value, String> {
        let members = validate_members(members)?;
        let tasks = validate_tasks(&members, task_inputs)?;
        let (plan_input, plan_history) = validate_create_plan(task_inputs, plan, input)?;
        self.created = true;
        self.members = members;
        self.tasks = tasks;
        self.messages.clear();
        self.next_seq = 0;
        self.next_fence = 0;
        self.clock_ms = now_ms;
        self.plan_input = plan_input;
        self.plan_history = plan_history;
        self.recompute_states();
        Ok(self.public_board())
    }

    fn handle_resume_plan(&self, actor: &str, input: &Value) -> Result<Value, String> {
        if actor != COORDINATOR {
            return Err("coordinator only".to_string());
        }
        let revision = self
            .plan_history
            .last()
            .ok_or_else(|| "team has no plan input".to_string())?;
        validate_plan_input(input)?;
        if input_hash(input) != revision.input_hash {
            return Err("team plan input hash mismatch".to_string());
        }
        Ok(self.public_board())
    }

    fn handle_revise(&mut self, actor: &str, plan: &Value, reason: &str) -> Result<Value, String> {
        if actor != COORDINATOR {
            return Err("coordinator only".to_string());
        }
        let revision = self
            .plan_history
            .last()
            .ok_or_else(|| "team has no plan input".to_string())?;
        if self.plan_history.len() >= MAX_PLAN_REVISIONS {
            return Err("team plan revision limit reached".to_string());
        }
        validate_reason(reason)?;
        let input = self
            .plan_input
            .as_ref()
            .ok_or_else(|| "team has no plan input".to_string())?;
        validate_plan_input(input)?;
        let document = validate_plan_document(plan)?;
        validate_task_scope(&document.tasks, input)?;
        validate_read_only_mode(&document.tasks, input)?;
        let fresh = validate_tasks(&self.members, &document.tasks)?;
        let (candidate, added, removed, changed) =
            merge_revision_tasks(&self.tasks, &document.tasks, fresh)?;
        let next_revision = revision
            .revision
            .checked_add(1)
            .ok_or_else(|| "team plan revision overflow".to_string())?;
        let new_revision = PlanRevision {
            revision: next_revision,
            input_hash: revision.input_hash.clone(),
            plan: plan.clone(),
            reason: reason.to_string(),
            added,
            removed,
            changed,
        };
        self.tasks = candidate;
        self.plan_history.push(new_revision);
        self.recompute_states();
        Ok(self.public_board())
    }

    fn expire_leases(&mut self, now_ms: u64) {
        let mut changed = false;
        for index in 0..self.tasks.len() {
            let active = matches!(
                self.tasks[index].state,
                TaskState::Claimed | TaskState::Running
            );
            let expired = active
                && self.tasks[index]
                    .lease_expires_ms
                    .is_some_and(|expires| now_ms >= expires);
            if !expired {
                continue;
            }
            let fence = self.bump_fence();
            let write = self.tasks[index].write;
            let task = &mut self.tasks[index];
            task.version = task.version.saturating_add(1);
            task.fence = fence;
            task.owner = None;
            task.lease_expires_ms = None;
            task.state = TaskState::Blocked;
            task.orphan = write;
            changed = true;
        }
        if changed {
            self.recompute_states();
        }
    }

    fn recompute_states(&mut self) {
        let done: BTreeSet<String> = self
            .tasks
            .iter()
            .filter(|task| task.state == TaskState::Done)
            .map(|task| task.id.clone())
            .collect();
        let active_writes: Vec<usize> = self
            .tasks
            .iter()
            .enumerate()
            .filter(|(_, task)| {
                task.write
                    && matches!(
                        task.state,
                        TaskState::Claimed | TaskState::Running | TaskState::Verifying
                    )
            })
            .map(|(index, _)| index)
            .collect();
        let updates: Vec<(usize, TaskState)> = self
            .tasks
            .iter()
            .enumerate()
            .map(|(index, task)| {
                let state = match task.state {
                    TaskState::Claimed
                    | TaskState::Running
                    | TaskState::Verifying
                    | TaskState::Done
                    | TaskState::Failed
                    | TaskState::Cancelled => task.state,
                    TaskState::Ready | TaskState::Blocked => {
                        if task.orphan
                            || !task.depends_on.iter().all(|dep| done.contains(dep))
                            || task.write
                                && active_writes
                                    .iter()
                                    .any(|&other| tasks_conflict(task, &self.tasks[other]))
                        {
                            TaskState::Blocked
                        } else {
                            TaskState::Ready
                        }
                    }
                };
                (index, state)
            })
            .collect();
        for (index, state) in updates {
            self.tasks[index].state = state;
        }
    }

    fn bump_fence(&mut self) -> u64 {
        self.next_fence = self.next_fence.saturating_add(1);
        self.next_fence
    }

    fn task_index(&self, task_id: &str) -> Result<usize, String> {
        self.tasks
            .iter()
            .position(|task| task.id == task_id)
            .ok_or_else(|| format!("unknown task: {task_id}"))
    }

    fn require_known(&self, actor: &str) -> Result<(), String> {
        if actor == COORDINATOR || self.members.iter().any(|member| member.id == actor) {
            Ok(())
        } else {
            Err(format!("unknown actor: {actor}"))
        }
    }

    fn require_member(&self, actor: &str) -> Result<&Member, String> {
        if actor == COORDINATOR {
            return Err("member actor required".to_string());
        }
        self.members
            .iter()
            .find(|member| member.id == actor)
            .ok_or_else(|| format!("unknown actor: {actor}"))
    }

    fn pending_for(&self, member_id: &str) -> usize {
        self.messages
            .iter()
            .filter(|message| message.to == member_id && !message.acked)
            .count()
    }

    fn task_has_active_write_conflict(&self, index: usize) -> bool {
        let task = &self.tasks[index];
        if !task.write {
            return false;
        }
        self.tasks.iter().enumerate().any(|(other_index, other)| {
            other_index != index
                && other.write
                && matches!(
                    other.state,
                    TaskState::Claimed | TaskState::Running | TaskState::Verifying
                )
                && tasks_conflict(task, other)
        })
    }

    fn handle_claim(
        &mut self,
        actor: &str,
        task_id: &str,
        version: u64,
        now: u64,
    ) -> Result<Value, String> {
        let (member_id, agent_type) = {
            let member = self.require_member(actor)?;
            (member.id.clone(), member.agent_type.clone())
        };
        let index = self.task_index(task_id)?;
        let mut idempotent = false;
        {
            let task = &self.tasks[index];
            if task.version == version
                && task.owner.as_deref() == Some(actor)
                && matches!(task.state, TaskState::Claimed | TaskState::Running)
                && task.fence > 0
            {
                idempotent = true;
            } else {
                if task.orphan {
                    return Err(format!("orphan task '{task_id}' requires reassign"));
                }
                if task.version != version {
                    return Err("stale task version".to_string());
                }
                if task.state != TaskState::Ready {
                    if self.task_has_active_write_conflict(index) {
                        return Err("write conflict: task serialized".to_string());
                    }
                    return Err(format!("task '{task_id}' is not claimable"));
                }
                if task.role != member_id && task.role != agent_type {
                    return Err("member role does not match task role".to_string());
                }
                if self.task_has_active_write_conflict(index) {
                    return Err("write conflict: task serialized".to_string());
                }
            }
        }
        if idempotent {
            return Ok(public_task(&self.tasks[index]));
        }
        let fence = self.bump_fence();
        {
            let task = &mut self.tasks[index];
            task.version = task.version.saturating_add(1);
            task.fence = fence;
            task.owner = Some(actor.to_string());
            task.state = TaskState::Claimed;
            task.attempt = task.attempt.saturating_add(1);
            task.lease_expires_ms = Some(now.saturating_add(LEASE_TTL_MS));
            task.orphan = false;
        }
        self.recompute_states();
        Ok(public_task(&self.tasks[index]))
    }

    fn handle_heartbeat(
        &mut self,
        actor: &str,
        task_id: &str,
        fence: u64,
        now: u64,
    ) -> Result<Value, String> {
        self.require_member(actor).map(|_| ())?;
        let index = self.task_index(task_id)?;
        {
            let task = &self.tasks[index];
            if !matches!(task.state, TaskState::Claimed | TaskState::Running) {
                return Err("task is not leased".to_string());
            }
            if task.owner.as_deref() != Some(actor) {
                return Err("actor is not the lease owner".to_string());
            }
            if task.fence != fence {
                return Err("stale fence".to_string());
            }
        }
        let task = &mut self.tasks[index];
        task.state = TaskState::Running;
        task.version = task.version.saturating_add(1);
        task.lease_expires_ms = Some(now.saturating_add(LEASE_TTL_MS));
        Ok(public_task(task))
    }

    fn handle_release(&mut self, actor: &str, task_id: &str, fence: u64) -> Result<Value, String> {
        self.require_member(actor).map(|_| ())?;
        let index = self.task_index(task_id)?;
        {
            let task = &self.tasks[index];
            if !matches!(task.state, TaskState::Claimed | TaskState::Running) {
                return Err("task is not leased".to_string());
            }
            if task.owner.as_deref() != Some(actor) {
                return Err("actor is not the lease owner".to_string());
            }
            if task.fence != fence {
                return Err("stale fence".to_string());
            }
        }
        let new_fence = self.bump_fence();
        let task = &mut self.tasks[index];
        task.version = task.version.saturating_add(1);
        task.fence = new_fence;
        task.owner = None;
        task.lease_expires_ms = None;
        task.orphan = false;
        task.state = TaskState::Blocked;
        self.recompute_states();
        Ok(public_task(&self.tasks[index]))
    }

    fn handle_complete(
        &mut self,
        actor: &str,
        task_id: &str,
        fence: u64,
        result: String,
        evidence: Vec<String>,
        agent_id: Option<String>,
    ) -> Result<Value, String> {
        if let Some(id) = &agent_id {
            validate_id("agent", id)?;
        }
        self.require_member(actor).map(|_| ())?;
        validate_result(&result, &evidence)?;
        let index = self.task_index(task_id)?;
        {
            let task = &self.tasks[index];
            if !matches!(task.state, TaskState::Claimed | TaskState::Running) {
                return Err("task is not leased".to_string());
            }
            if task.owner.as_deref() != Some(actor) {
                return Err("actor is not the lease owner".to_string());
            }
            if task.fence != fence {
                return Err("stale fence".to_string());
            }
        }
        let task = &mut self.tasks[index];
        task.version = task.version.saturating_add(1);
        task.state = TaskState::Verifying;
        task.agent_id = agent_id;
        task.result = Some(result);
        task.evidence = evidence;
        task.lease_expires_ms = None;
        task.orphan = false;
        Ok(public_task(task))
    }

    fn handle_fail(
        &mut self,
        actor: &str,
        task_id: &str,
        fence: u64,
        reason: String,
    ) -> Result<Value, String> {
        self.require_member(actor).map(|_| ())?;
        validate_reason(&reason)?;
        let index = self.task_index(task_id)?;
        {
            let task = &self.tasks[index];
            if !matches!(task.state, TaskState::Claimed | TaskState::Running) {
                return Err("task is not leased".to_string());
            }
            if task.owner.as_deref() != Some(actor) {
                return Err("actor is not the lease owner".to_string());
            }
            if task.fence != fence {
                return Err("stale fence".to_string());
            }
        }
        let new_fence = self.bump_fence();
        {
            let task = &mut self.tasks[index];
            task.version = task.version.saturating_add(1);
            task.fence = new_fence;
            task.owner = None;
            task.lease_expires_ms = None;
            task.orphan = false;
            task.state = TaskState::Failed;
            task.reason = Some(reason.clone());
            push_reason(&mut task.reasons, reason);
        }
        self.recompute_states();
        Ok(public_task(&self.tasks[index]))
    }

    fn handle_verify(
        &mut self,
        actor: &str,
        task_id: &str,
        fence: u64,
        approved: bool,
        reason: String,
    ) -> Result<Value, String> {
        self.require_member(actor).map(|_| ())?;
        validate_reason(&reason)?;
        let index = self.task_index(task_id)?;
        {
            let task = &self.tasks[index];
            if task.state != TaskState::Verifying {
                return Err("task is not verifying".to_string());
            }
            if task.fence != fence {
                return Err("stale fence".to_string());
            }
            if task.owner.as_deref() == Some(actor) {
                return Err("verifier must differ from completer".to_string());
            }
        }
        let new_fence = self.bump_fence();
        {
            let task = &mut self.tasks[index];
            task.version = task.version.saturating_add(1);
            task.fence = new_fence;
            if !approved {
                task.owner = None;
            }
            task.lease_expires_ms = None;
            task.reason = Some(reason.clone());
            push_reason(&mut task.reasons, reason);
            if approved {
                task.state = TaskState::Done;
            } else {
                task.verification_failures = task.verification_failures.saturating_add(1);
                if task.verification_failures >= 2 {
                    task.state = TaskState::Failed;
                } else {
                    task.state = TaskState::Blocked;
                }
            }
        }
        self.recompute_states();
        let mut value = public_task(&self.tasks[index]);
        if let Some(object) = value.as_object_mut() {
            object.insert("approved".to_string(), Value::Bool(approved));
        }
        Ok(value)
    }

    fn handle_reassign(
        &mut self,
        actor: &str,
        task_id: &str,
        version: u64,
        member_id: &str,
        now: u64,
    ) -> Result<Value, String> {
        if actor != COORDINATOR {
            return Err("coordinator only".to_string());
        }
        if !self.members.iter().any(|member| member.id == member_id) {
            return Err(format!("unknown member: {member_id}"));
        }
        let index = self.task_index(task_id)?;
        {
            let task = &self.tasks[index];
            if task.version != version {
                return Err("stale task version".to_string());
            }
            if matches!(task.state, TaskState::Done | TaskState::Cancelled) {
                return Err("task is terminal".to_string());
            }
        }
        let fence = self.bump_fence();
        {
            let task = &mut self.tasks[index];
            task.version = task.version.saturating_add(1);
            task.fence = fence;
            task.owner = Some(member_id.to_string());
            task.state = TaskState::Claimed;
            task.attempt = task.attempt.saturating_add(1);
            task.lease_expires_ms = Some(now.saturating_add(LEASE_TTL_MS));
            task.orphan = false;
            task.agent_id = None;
            task.result = None;
            task.evidence.clear();
            task.reason = None;
            task.verification_failures = 0;
        }
        self.recompute_states();
        Ok(public_task(&self.tasks[index]))
    }

    fn handle_cancel(&mut self, actor: &str, task_id: Option<&str>) -> Result<Value, String> {
        if actor != COORDINATOR {
            return Err("coordinator only".to_string());
        }
        let mut targeted = vec![false; self.tasks.len()];
        if let Some(root_id) = task_id {
            let root = self.task_index(root_id)?;
            if self.tasks[root].state == TaskState::Done {
                return Err("task already done".to_string());
            }
            targeted[root] = true;
            let mut changed = true;
            while changed {
                changed = false;
                for (index, task) in self.tasks.iter().enumerate() {
                    if targeted[index] {
                        continue;
                    }
                    let depends_on_targeted = task.depends_on.iter().any(|dep| {
                        self.tasks
                            .iter()
                            .enumerate()
                            .any(|(other, candidate)| targeted[other] && candidate.id == *dep)
                    });
                    if depends_on_targeted {
                        targeted[index] = true;
                        changed = true;
                    }
                }
            }
        } else {
            for (index, task) in self.tasks.iter().enumerate() {
                targeted[index] = !matches!(task.state, TaskState::Done | TaskState::Cancelled);
            }
        }
        let mut cancelled = Vec::new();
        for (index, target) in targeted.into_iter().enumerate() {
            if !target
                || matches!(
                    self.tasks[index].state,
                    TaskState::Done | TaskState::Cancelled
                )
            {
                continue;
            }
            let fence = self.bump_fence();
            let task = &mut self.tasks[index];
            task.version = task.version.saturating_add(1);
            task.fence = fence;
            task.owner = None;
            task.lease_expires_ms = None;
            task.orphan = false;
            task.state = TaskState::Cancelled;
            cancelled.push(task.id.clone());
        }
        self.recompute_states();
        let mut value = self.public_board();
        if let Some(object) = value.as_object_mut() {
            object.insert("cancelled".to_string(), json!(cancelled));
        }
        Ok(value)
    }

    fn handle_send(
        &mut self,
        actor: &str,
        to: &str,
        body: String,
        request_id: &str,
    ) -> Result<Value, String> {
        self.require_known(actor)?;
        if !self.members.iter().any(|member| member.id == to) {
            return Err(format!("unknown recipient: {to}"));
        }
        if body.len() > MAX_MESSAGE_BYTES {
            return Err("message exceeds 8 KiB limit".to_string());
        }
        validate_token("requestId", request_id)?;
        if let Some(existing) = self
            .messages
            .iter()
            .find(|message| message.from == actor && message.request_id == request_id)
        {
            return Ok(public_message(existing));
        }
        if self.pending_for(to) >= MAX_PENDING_PER_MEMBER {
            return Err("backpressure: recipient inbox is full".to_string());
        }
        if self.messages.len() >= MAX_MESSAGES {
            return Err("backpressure: team message store is full".to_string());
        }
        let seq = self.next_seq.saturating_add(1);
        self.next_seq = seq;
        let message = Message {
            id: format!("msg-{seq}"),
            from: actor.to_string(),
            to: to.to_string(),
            body,
            seq,
            request_id: request_id.to_string(),
            acked: false,
        };
        let value = public_message(&message);
        self.messages.push(message);
        Ok(value)
    }

    fn handle_inbox(&self, actor: &str, after: u64) -> Result<Value, String> {
        self.require_member(actor).map(|_| ())?;
        let mut cursor = after;
        let mut messages = Vec::new();
        for message in &self.messages {
            if message.to == actor && message.seq > after && !message.acked {
                cursor = message.seq;
                messages.push(public_message(message));
            }
        }
        Ok(json!({
            "messages": messages,
            "cursor": cursor,
            "pending": self.pending_for(actor)
        }))
    }

    fn handle_ack(&mut self, actor: &str, seq: u64) -> Result<Value, String> {
        self.require_member(actor).map(|_| ())?;
        let index = self
            .messages
            .iter()
            .position(|message| message.seq == seq)
            .ok_or_else(|| format!("unknown message sequence: {seq}"))?;
        if self.messages[index].to != actor {
            return Err("message belongs to another recipient".to_string());
        }
        self.messages[index].acked = true;
        Ok(json!({
            "seq": seq,
            "acked": true,
            "pending": self.pending_for(actor)
        }))
    }
}

fn validate_create_plan(
    task_inputs: &[TaskInput],
    plan: Option<&Value>,
    input: Option<&Value>,
) -> Result<(Option<Value>, Vec<PlanRevision>), String> {
    match (plan, input) {
        (None, None) => Ok((None, Vec::new())),
        (Some(plan), Some(input)) => {
            validate_plan_input(input)?;
            let document = validate_plan_document(plan)?;
            if document.tasks != task_inputs {
                return Err("initial plan tasks must exactly match team tasks".into());
            }
            validate_task_scope(&document.tasks, input)?;
            validate_read_only_mode(&document.tasks, input)?;
            let added = document.tasks.iter().map(|task| task.id.clone()).collect();
            let revision = PlanRevision {
                revision: 1,
                input_hash: input_hash(input),
                plan: plan.clone(),
                reason: "initial".to_string(),
                added,
                removed: Vec::new(),
                changed: Vec::new(),
            };
            Ok((Some(input.clone()), vec![revision]))
        }
        _ => Err("plan and input must be provided together".into()),
    }
}

fn validate_plan_document(plan: &Value) -> Result<PlanDocument, String> {
    let document: PlanDocument = serde_json::from_value(plan.clone())
        .map_err(|error| format!("invalid plan schema: {error}"))?;
    if document.plan_version != PLAN_VERSION {
        return Err(format!(
            "unsupported planVersion: {}",
            document.plan_version
        ));
    }
    if document.tasks.is_empty() || document.tasks.len() > MAX_TASKS {
        return Err("plan tasks must be between 1 and the team limit".into());
    }
    validate_plan_strings("outputs", &document.outputs)?;
    validate_plan_strings("evidence", &document.evidence)?;
    Ok(document)
}

fn validate_plan_strings(kind: &str, values: &[String]) -> Result<(), String> {
    if values.len() > MAX_ACCEPTANCE {
        return Err(format!("too many plan {kind} items"));
    }
    if values.iter().any(|item| item.len() > MAX_REASON_BYTES) {
        return Err(format!("plan {kind} item exceeds size limit"));
    }
    Ok(())
}

fn validate_plan_input(input: &Value) -> Result<(), String> {
    let object = input
        .as_object()
        .ok_or_else(|| "plan input must be an object".to_string())?;
    let scope = object
        .get("scope")
        .and_then(Value::as_array)
        .ok_or_else(|| "plan input requires a scope array".to_string())?;
    if scope.is_empty() {
        return Err("plan input scope must not be empty".into());
    }
    for item in scope {
        let path = item
            .as_str()
            .ok_or_else(|| "plan input scope items must be strings".to_string())?;
        validate_scope_path(path)?;
    }
    let mode = object
        .get("mode")
        .and_then(Value::as_str)
        .ok_or_else(|| "plan input requires a mode".to_string())?;
    if !matches!(mode, "review" | "implement") {
        return Err("plan input mode must be review or implement".into());
    }
    if let Some(goal) = object.get("goal")
        && !goal.is_string()
    {
        return Err("plan input goal must be a string".into());
    }
    if let Some(model) = object.get("model")
        && !model.is_string()
    {
        return Err("plan input model must be a string".into());
    }
    validate_optional_strings(object, "constraints")?;
    validate_optional_strings(object, "acceptance")?;
    if let Some(distribution) = object.get("distribution") {
        validate_distribution(distribution)?;
    }
    Ok(())
}

fn validate_optional_strings(
    object: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<(), String> {
    let Some(value) = object.get(field) else {
        return Ok(());
    };
    let items = value
        .as_array()
        .ok_or_else(|| format!("plan input {field} must be an array"))?;
    if items.iter().any(|item| !item.is_string()) {
        return Err(format!("plan input {field} items must be strings"));
    }
    Ok(())
}

fn validate_distribution(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| "plan input distribution must be an object".to_string())?;
    let workers = object.get("workers").and_then(Value::as_u64);
    let parallelism = object.get("parallelism").and_then(Value::as_u64);
    if let Some(workers) = workers
        && !(1..=16).contains(&workers)
    {
        return Err("plan input distribution workers must be 1..16".into());
    }
    if let Some(parallelism) = parallelism
        && !(1..=16).contains(&parallelism)
    {
        return Err("plan input distribution parallelism must be 1..16".into());
    }
    if let (Some(workers), Some(parallelism)) = (workers, parallelism)
        && parallelism > workers
    {
        return Err("plan input distribution parallelism exceeds workers".into());
    }
    Ok(())
}

fn validate_scope_path(raw: &str) -> Result<(), String> {
    if raw.is_empty()
        || raw.len() > MAX_PATH_BYTES
        || raw.chars().any(char::is_control)
        || raw.starts_with(['/', '\\'])
        || raw.contains(':')
    {
        return Err("invalid scope path".into());
    }
    if raw == "." {
        return Ok(());
    }
    let normalized = normalize_path(raw);
    if normalized.is_empty()
        || normalized
            .iter()
            .any(|component| component == ".." || component == ".git")
    {
        return Err("invalid scope path".into());
    }
    Ok(())
}

fn scope_components(input: &Value) -> Result<Vec<Vec<String>>, String> {
    let scope = input
        .as_object()
        .and_then(|object| object.get("scope"))
        .and_then(Value::as_array)
        .ok_or_else(|| "plan input requires a scope array".to_string())?;
    Ok(scope
        .iter()
        .filter_map(Value::as_str)
        .map(|path| {
            if path == "." {
                Vec::new()
            } else {
                normalize_path(path)
            }
        })
        .collect())
}

fn validate_task_scope(tasks: &[TaskInput], input: &Value) -> Result<(), String> {
    let scopes = scope_components(input)?;
    for task in tasks {
        for path in &task.paths {
            let components = normalize_path(path);
            let allowed = scopes.iter().any(|scope| {
                scope.is_empty() || (!components.is_empty() && components.starts_with(scope))
            });
            if !allowed {
                return Err(format!(
                    "task '{}' path '{path}' is outside input scope",
                    task.id
                ));
            }
        }
    }
    Ok(())
}

fn validate_read_only_mode(tasks: &[TaskInput], input: &Value) -> Result<(), String> {
    let review = input
        .as_object()
        .and_then(|object| object.get("mode"))
        .and_then(Value::as_str)
        == Some("review");
    if review && tasks.iter().any(|task| task.write) {
        return Err("review mode plan cannot include write tasks".into());
    }
    Ok(())
}

fn is_revisable(task: &Task) -> bool {
    matches!(task.state, TaskState::Blocked | TaskState::Ready)
        && (task.attempt == 0 || (!task.write && task.verification_failures == 1))
        && !task.orphan
        && task.owner.is_none()
}

fn task_matches_input(task: &Task, input: &TaskInput) -> bool {
    task.id == input.id
        && task.title == input.title
        && task.depends_on == input.depends_on
        && task.role == input.role
        && task.paths == input.paths
        && task.acceptance == input.acceptance
        && task.write == input.write
        && task.priority == input.priority
}

type RevisionTasks = (Vec<Task>, Vec<String>, Vec<String>, Vec<String>);

fn merge_revision_tasks(
    old: &[Task],
    inputs: &[TaskInput],
    fresh: Vec<Task>,
) -> Result<RevisionTasks, String> {
    let old_map: BTreeMap<&str, &Task> = old.iter().map(|task| (task.id.as_str(), task)).collect();
    let new_ids: BTreeSet<&str> = inputs.iter().map(|task| task.id.as_str()).collect();
    let mut removed = Vec::new();
    for task in old {
        if !new_ids.contains(task.id.as_str()) {
            if !is_revisable(task) || task.attempt != 0 {
                return Err(format!("cannot remove non-pending task '{}'", task.id));
            }
            removed.push(task.id.clone());
        }
    }
    let mut candidate = Vec::with_capacity(inputs.len());
    let mut added = Vec::new();
    let mut changed = Vec::new();
    for (input, mut new_task) in inputs.iter().zip(fresh) {
        if let Some(old_task) = old_map.get(input.id.as_str()) {
            if !is_revisable(old_task) {
                if !task_matches_input(old_task, input) {
                    return Err(format!("cannot change non-pending task '{}'", input.id));
                }
                candidate.push((*old_task).clone());
            } else if task_matches_input(old_task, input) {
                candidate.push((*old_task).clone());
            } else {
                if old_task.attempt != 0 && new_task.write {
                    return Err("cannot promote a retried task to writer".into());
                }
                new_task.verification_failures = old_task.verification_failures;
                new_task.reasons.clone_from(&old_task.reasons);
                new_task.attempt = old_task.attempt;
                new_task.fence = old_task.fence;
                new_task.version = old_task.version.saturating_add(1);
                changed.push(input.id.clone());
                candidate.push(new_task);
            }
        } else {
            added.push(input.id.clone());
            candidate.push(new_task);
        }
    }
    Ok((candidate, added, removed, changed))
}

fn valid_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn canonical_json(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => serde_json::to_string(text).unwrap_or_default(),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(canonical_json).collect();
            format!("[{}]", parts.join(","))
        }
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|left, right| left.0.cmp(right.0));
            let parts: Vec<String> = entries
                .iter()
                .map(|(key, item)| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(key).unwrap_or_default(),
                        canonical_json(item)
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
    }
}

#[must_use]
pub(crate) fn input_hash(input: &Value) -> String {
    crate::team_host::digest_hex(canonical_json(input).as_bytes())
}

fn validate_members(input: &[MemberInput]) -> Result<Vec<Member>, String> {
    if input.is_empty() || input.len() > MAX_MEMBERS {
        return Err("members must be between 1 and the team limit".to_string());
    }
    let mut ids = BTreeSet::new();
    let mut members = Vec::with_capacity(input.len());
    for item in input {
        validate_id("member id", &item.id)?;
        if item.id.starts_with('@') {
            return Err("member ids cannot use the reserved @ namespace".to_string());
        }
        validate_name("agentType", &item.agent_type)?;
        if item.agent_type == COORDINATOR {
            return Err("agentType is reserved".to_string());
        }
        if !ids.insert(item.id.clone()) {
            let id = &item.id;
            return Err(format!("duplicate member id: {id}"));
        }
        members.push(Member {
            id: item.id.clone(),
            agent_type: item.agent_type.clone(),
        });
    }
    Ok(members)
}

fn validate_tasks(members: &[Member], input: &[TaskInput]) -> Result<Vec<Task>, String> {
    if input.is_empty() || input.len() > MAX_TASKS {
        return Err("tasks must be between 1 and the team limit".to_string());
    }
    let mut roles = BTreeSet::new();
    for member in members {
        roles.insert(member.id.as_str());
        roles.insert(member.agent_type.as_str());
    }
    let mut ids = BTreeMap::new();
    for (index, item) in input.iter().enumerate() {
        validate_task_fields(&roles, item)?;
        if ids.insert(item.id.clone(), index).is_some() {
            let id = &item.id;
            return Err(format!("duplicate task id: {id}"));
        }
    }
    validate_dependencies(input, &ids)?;
    let tasks = input
        .iter()
        .map(|item| Task {
            id: item.id.clone(),
            title: item.title.clone(),
            depends_on: item.depends_on.clone(),
            role: item.role.clone(),
            paths: item.paths.clone(),
            acceptance: item.acceptance.clone(),
            write: item.write,
            priority: item.priority,
            state: TaskState::Blocked,
            version: 0,
            owner: None,
            fence: 0,
            attempt: 0,
            agent_id: None,
            result: None,
            evidence: Vec::new(),
            reason: None,
            reasons: Vec::new(),
            orphan: false,
            lease_expires_ms: None,
            verification_failures: 0,
        })
        .collect();
    Ok(tasks)
}

fn validate_task_fields(roles: &BTreeSet<&str>, item: &TaskInput) -> Result<(), String> {
    let id = &item.id;
    validate_id("task id", id)?;
    if item.title.trim().is_empty() || item.title.len() > MAX_TITLE_BYTES {
        return Err(format!("invalid title for task {id}"));
    }
    if !roles.contains(item.role.as_str()) {
        let role = &item.role;
        return Err(format!(
            "role '{role}' does not match any member agentType or id"
        ));
    }
    if item.write && item.paths.is_empty() {
        return Err(format!("write task {id} needs declared paths"));
    }
    if item.paths.len() > MAX_PATHS {
        return Err(format!("too many paths for task {id}"));
    }
    for path in &item.paths {
        if path.trim().is_empty()
            || path.len() > MAX_PATH_BYTES
            || path.starts_with(['/', '\\'])
            || path.contains(':')
            || path.chars().any(char::is_control)
            || normalize_path(path)
                .iter()
                .any(|p| p == ".." || p == ".git")
            || (item.write && normalize_path(path).is_empty())
        {
            return Err(format!("invalid path in task {id}"));
        }
    }
    if item.acceptance.len() > MAX_ACCEPTANCE {
        return Err(format!("too many acceptance items for task {id}"));
    }
    if item
        .acceptance
        .iter()
        .any(|item| item.len() > MAX_REASON_BYTES)
    {
        return Err(format!("acceptance item too large for task {id}"));
    }
    if item.depends_on.len() > MAX_TASKS {
        return Err(format!("too many dependencies for task {id}"));
    }
    Ok(())
}

fn validate_dependencies(input: &[TaskInput], ids: &BTreeMap<String, usize>) -> Result<(), String> {
    let mut indegree = vec![0usize; input.len()];
    let mut edges: Vec<Vec<usize>> = vec![Vec::new(); input.len()];
    for (index, item) in input.iter().enumerate() {
        let task_id = &item.id;
        for dependency in &item.depends_on {
            let dependency_index = ids
                .get(dependency.as_str())
                .copied()
                .ok_or_else(|| format!("unknown dependency '{dependency}' in task {task_id}"))?;
            edges[dependency_index].push(index);
            indegree[index] = indegree[index].saturating_add(1);
        }
    }
    let mut queue: VecDeque<usize> = indegree
        .iter()
        .enumerate()
        .filter(|(_, degree)| **degree == 0)
        .map(|(index, _)| index)
        .collect();
    let mut visited = 0usize;
    while let Some(node) = queue.pop_front() {
        visited += 1;
        for &next in &edges[node] {
            indegree[next] = indegree[next].saturating_sub(1);
            if indegree[next] == 0 {
                queue.push_back(next);
            }
        }
    }
    if visited != input.len() {
        return Err("task dependencies contain a cycle".to_string());
    }
    Ok(())
}

fn validate_id(kind: &str, value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > MAX_ID_BYTES
        || value.trim() != value
        || value.chars().any(char::is_control)
    {
        return Err(format!("invalid {kind}"));
    }
    Ok(())
}

fn validate_name(kind: &str, value: &str) -> Result<(), String> {
    if value.trim().is_empty() || value.len() > MAX_ID_BYTES || value.chars().any(char::is_control)
    {
        return Err(format!("invalid {kind}"));
    }
    Ok(())
}

fn validate_token(kind: &str, value: &str) -> Result<(), String> {
    if value.trim().is_empty() || value.len() > MAX_ID_BYTES || value.chars().any(char::is_control)
    {
        return Err(format!("invalid {kind}"));
    }
    Ok(())
}

fn validate_result(result: &str, evidence: &[String]) -> Result<(), String> {
    if result.len() > MAX_RESULT_BYTES {
        return Err("result exceeds size limit".to_string());
    }
    if evidence.len() > MAX_EVIDENCE {
        return Err("too many evidence items".to_string());
    }
    if evidence
        .iter()
        .any(|item| item.len() > MAX_EVIDENCE_ITEM_BYTES)
    {
        return Err("evidence item exceeds size limit".to_string());
    }
    Ok(())
}

fn validate_reason(reason: &str) -> Result<(), String> {
    if reason.len() > MAX_REASON_BYTES {
        return Err("reason exceeds size limit".to_string());
    }
    Ok(())
}

fn push_reason(reasons: &mut Vec<String>, reason: String) {
    if reasons.len() >= MAX_REASON_HISTORY {
        reasons.remove(0);
    }
    reasons.push(reason);
}

fn normalize_path(raw: &str) -> Vec<String> {
    let mut components = Vec::new();
    for segment in raw.replace('\\', "/").split('/') {
        let lower = segment.to_lowercase();
        if lower.is_empty() || lower == "." {
            continue;
        }
        if lower == ".." {
            if components
                .last()
                .is_some_and(|last: &String| last.as_str() != "..")
            {
                components.pop();
            } else {
                components.push("..".to_string());
            }
            continue;
        }
        let trimmed = lower.trim_end_matches([' ', '.']);
        if !trimmed.is_empty() {
            components.push(trimmed.to_string());
        }
    }
    components
}

fn paths_overlap(left: &[String], right: &[String]) -> bool {
    left.iter()
        .zip(right.iter())
        .all(|(left_component, right_component)| left_component == right_component)
}

fn tasks_conflict(left: &Task, right: &Task) -> bool {
    if !left.write || !right.write {
        return false;
    }
    left.paths.iter().any(|left_path| {
        let normalized_left = normalize_path(left_path);
        right
            .paths
            .iter()
            .any(|right_path| paths_overlap(&normalized_left, &normalize_path(right_path)))
    })
}

fn public_task(task: &Task) -> Value {
    json!({
        "id": task.id,
        "title": task.title,
        "dependsOn": task.depends_on,
        "role": task.role,
        "paths": task.paths,
        "acceptance": task.acceptance,
        "write": task.write,
        "priority": task.priority,
        "state": task.state,
        "version": task.version,
        "owner": task.owner,
        "fence": task.fence,
        "attempt": task.attempt,
        "agentId":task.agent_id,"result": task.result,
        "evidence": task.evidence,
        "reason": task.reason,
        "reasons": task.reasons,
        "orphan": task.orphan
    })
}

fn public_revision(revision: &PlanRevision) -> Value {
    json!({
        "revision": revision.revision,
        "inputHash": revision.input_hash,
        "plan": revision.plan,
        "reason": revision.reason,
        "added": revision.added,
        "removed": revision.removed,
        "changed": revision.changed
    })
}

fn public_member(member: &Member) -> Value {
    json!({"id": member.id, "agentType": member.agent_type})
}

fn public_message(message: &Message) -> Value {
    json!({
        "id": message.id,
        "from": message.from,
        "to": message.to,
        "body": message.body,
        "seq": message.seq,
        "requestId": message.request_id,
        "acked": message.acked
    })
}

#[cfg(test)]
mod tests;
