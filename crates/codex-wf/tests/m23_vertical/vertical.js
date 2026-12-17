export const meta = {
  name: 'm23-vertical',
  description: 'Integrated offline vertical fixture for M23-T1',
  sandbox: 'workspace-write',
  phases: [
    { title: 'Plan' },
    { title: 'Work' },
    { title: 'Verify' },
    { title: 'Audit' },
    { title: 'Report' },
  ],
  argsSchema: {
    type: 'object',
    additionalProperties: false,
    required: ['fixture'],
    properties: {
      fixture: { type: 'string', minLength: 1, maxLength: 128 },
    },
  },
};

const plan = {
  planVersion: 1,
  tasks: [
    {
      id: 'patch',
      title: 'Generate isolated patch',
      dependsOn: [],
      role: 'worker-1',
      paths: ['src/value.txt'],
      acceptance: ['isolated worktree contains corrected value'],
      write: true,
      priority: 2,
    },
    {
      id: 'audit',
      title: 'Audit isolated patch',
      dependsOn: ['patch'],
      role: 'worker-2',
      paths: ['src/value.txt'],
      acceptance: ['audit confirms isolated patch'],
      write: false,
      priority: 1,
    },
  ],
  outputs: ['patch', 'audit'],
  evidence: ['isolated worktree diff and independent reviews'],
  stop: false,
};
const input = {
  goal: 'M23 vertical fixture ' + args.fixture,
  scope: ['src/value.txt'],
  constraints: ['offline synthetic fixture'],
  acceptance: ['isolated patch is verified'],
  mode: 'implement',
};

function findTask(board, id) {
  const task = board.tasks.find(item => item.id === id);
  if (!task) throw Error('missing team task: ' + id);
  return task;
}

phase('Plan');
let session = await team.resumePlan(input);
if (session === null || session === undefined) {
  session = await team.create({
    members: [
      { id: 'worker-1', agentType: 'general-purpose' },
      { id: 'worker-2', agentType: 'general-purpose' },
      { id: 'reviewer', agentType: 'code-reviewer' },
    ],
    tasks: plan.tasks,
    plan,
    input,
  });
}

phase('Work');
let board = await session.board();
let patchTask = findTask(board, 'patch');
if (patchTask.state === 'ready' || patchTask.state === 'blocked') {
  if (patchTask.orphan) throw Error('orphan patch task requires reconciliation');
  const worker = session.member('worker-1');
  const claim = await worker.claim('patch', patchTask.version);
  const fence = claim.fence;
  const report = await agent(
    'Generate the isolated patch for task patch. Work only in the assigned worktree and report the corrected value.',
    {
      label: 'Patch',
      phase: 'Work',
      agentType: 'general-purpose',
      sandbox: 'workspace-write',
      isolation: 'worktree',
    },
  );
  if (!report || typeof report !== 'object' || !report.worktree) {
    throw Error('patch agent did not return an isolated worktree');
  }
  const diff = await worktree.diff(report.worktree, { maxBytes: 65536 });
  const record = {
    note: typeof report.result === 'string' ? report.result : JSON.stringify(report.result),
    patch: {
      files: diff.files,
      content: diff.content,
      stat: diff.stat,
      empty: diff.empty,
      truncated: diff.truncated,
    },
  };
  await worker.heartbeat('patch', fence);
  await worker.complete('patch', fence, JSON.stringify(record), ['isolated worktree patch']);
  board = await session.board();
  patchTask = findTask(board, 'patch');
}

phase('Verify');
if (patchTask.state === 'verifying') {
  const review = await session.review(
    'reviewer',
    'patch',
    patchTask.fence,
    'Verify the isolated patch satisfies the patch task acceptance.',
    { label: 'Review patch', phase: 'Verify' },
  );
  if (!review.approved) throw Error('patch rejected: ' + review.reason);
  board = await session.board();
  patchTask = findTask(board, 'patch');
}
if (patchTask.state !== 'done') throw Error('patch task did not complete: ' + patchTask.state);
const patchRecord = JSON.parse(patchTask.result);

phase('Audit');
board = await session.board();
let auditTask = findTask(board, 'audit');
if (auditTask.state === 'ready' || auditTask.state === 'blocked') {
  if (auditTask.orphan) throw Error('orphan audit task requires reconciliation');
  await session.work(
    'worker-2',
    'audit',
    auditTask.version,
    'Audit the verified isolated patch and report the observed evidence.',
    { label: 'Audit', phase: 'Audit' },
  );
  board = await session.board();
  auditTask = findTask(board, 'audit');
}
if (auditTask.state === 'verifying') {
  const review = await session.review(
    'reviewer',
    'audit',
    auditTask.fence,
    'Verify the audit independently against the patch evidence.',
    { label: 'Review audit', phase: 'Audit' },
  );
  if (!review.approved) throw Error('audit rejected: ' + review.reason);
  board = await session.board();
  auditTask = findTask(board, 'audit');
}
if (auditTask.state !== 'done') throw Error('audit task did not complete: ' + auditTask.state);

phase('Report');
const finalBoard = await session.board();
const finalAudit = findTask(finalBoard, 'audit');
return {
  fixture: args.fixture,
  patch: patchRecord.patch,
  note: patchRecord.note,
  audit: { result: finalAudit.result, evidence: finalAudit.evidence },
  tasks: finalBoard.tasks.map(task => ({
    id: task.id,
    state: task.state,
    owner: task.owner,
    write: task.write,
    paths: task.paths,
    result: task.id === 'patch' ? JSON.parse(task.result) : task.result,
    evidence: task.evidence,
    reason: task.reason,
    orphan: task.orphan,
  })),
  planHistory: (finalBoard.planHistory || []).map(entry => ({
    revision: entry.revision,
    inputHash: entry.inputHash,
    reason: entry.reason,
    added: entry.added,
    removed: entry.removed,
    changed: entry.changed,
  })),
};
