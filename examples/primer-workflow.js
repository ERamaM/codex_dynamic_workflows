export const meta = {
  name: 'primer-workflow',
  description: 'Check the runtime, arguments, and budget without agents or quota',
  sandbox: 'read-only',
  phases: [{ title: 'Check' }],
};
phase('Check');
log('This example does not call Codex or run agents.');
return { args, budget: budget.total, remaining: budget.remaining() };
