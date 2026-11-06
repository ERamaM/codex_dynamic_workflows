export const meta = {
  name: 'three-agents',
  description: 'Minimal real read-only agents with local schema validation',
  sandbox: 'read-only',
  phases: [{title: 'Verify'}],
};
phase('Verify');
const schema = {
  type: 'object', properties: {index: {type: 'integer'}},
  required: ['index'], additionalProperties: false,
};
return await parallel([1, 2, 3].map(index => () => agent(
  `Return only JSON with index equal to ${index}. Do not call tools.`,
  {schema, label: `agent ${index}`},
)));
