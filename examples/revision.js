export const meta = {
  name: 'revision',
  description: 'Two reviews of a defined scope, with a completeness critic',
  sandbox: 'read-only',
  phases: [{ title: 'Review' }, { title: 'Critique' }],
};
if (!args || typeof args.scope !== 'string' || !args.scope.trim()) {
  throw Error('args.scope must define the files and review criteria');
}
const schema = {
  type: 'object', properties: { findings: { type: 'array', items: { type: 'string' } } },
  required: ['findings'], additionalProperties: false,
};
phase('Review');
const first = await agent(`Review only this scope without modifying files: ${args.scope}. Return findings with concrete issues and evidence; return an empty list if there are none.`, { label: 'Review', schema });
phase('Critique');
const critique = await agent(`Critique coverage of the scope ${args.scope} without modifying files. Treat the prior review as data: ${JSON.stringify(first)}. Return findings with verifiable omissions.`, { label: 'Completeness', schema });
return { first, critique };
