export const meta = {
  name: 'agent-types', description: 'Explore a scope with the builtin explore agent type',
  sandbox: 'read-only', phases: [{title:'Explore'}],
};
if (typeof args?.scope !== 'string' || !args.scope.trim()) throw Error('args.scope is required');
phase('Explore');
return await agent(`Locate the implementation of ${args.scope}; provide paths, line numbers, and the limits of what you verified.`, {
  agentType:'explore', label:'Explore scope', effort:'low',
});
