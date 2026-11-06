export const meta = {
  name: 'primer-workflow',
  description: 'Comprueba runtime, argumentos y presupuesto sin agentes ni cuota',
  sandbox: 'read-only',
  phases: [{ title: 'Comprobar' }],
};
phase('Comprobar');
log('Este ejemplo no llama a Codex ni ejecuta agentes.');
return { args, budget: budget.total, remaining: budget.remaining() };
