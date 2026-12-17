export const meta = {
  name: 'luna-dos-tres',
  description: 'Dos agentes Luna responden con 2 y 3, respectivamente.',
  sandbox: 'read-only',
  phases: [{ title: 'Responder' }],
};

phase('Responder');
const results = await parallel([
  () => agent('Responde exclusivamente con el numero 2. No uses herramientas.', {
    label: 'Luna 2', model: 'gpt-6-luna', effort: 'low', sandbox: 'read-only',
  }),
  () => agent('Responde exclusivamente con el numero 3. No uses herramientas.', {
    label: 'Luna 3', model: 'gpt-6-luna', effort: 'low', sandbox: 'read-only',
  }),
]);
return results;
