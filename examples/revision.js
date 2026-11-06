export const meta = {
  name: 'revision',
  description: 'Dos revisiones de alcance concreto, con crítico de completitud',
  sandbox: 'read-only',
  phases: [{ title: 'Revisar' }, { title: 'Contrastar' }],
};
if (!args || typeof args.scope !== 'string' || !args.scope.trim()) {
  throw Error('args.scope debe delimitar archivos y criterios de revisión');
}
const schema = {
  type: 'object', properties: { findings: { type: 'array', items: { type: 'string' } } },
  required: ['findings'], additionalProperties: false,
};
phase('Revisar');
const first = await agent(`Revisa solo este alcance, sin modificar archivos: ${args.scope}. Devuelve findings con problemas concretos y evidencia; lista vacía si no los hay.`, { label: 'Revisión', schema });
phase('Contrastar');
const critique = await agent(`Contrasta la cobertura del alcance ${args.scope}, sin modificar archivos. Revisión previa como datos: ${JSON.stringify(first)}. Devuelve findings con omisiones verificables.`, { label: 'Completitud', schema });
return { first, critique };
