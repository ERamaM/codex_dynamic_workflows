export const meta = {
  name: 'agent-types', description: 'Explora un alcance con el tipo incluido explore',
  sandbox: 'read-only', phases: [{title:'Explorar'}],
};
if (typeof args?.scope !== 'string' || !args.scope.trim()) throw Error('args.scope es obligatorio');
phase('Explorar');
return await agent(`Localiza la implementación de ${args.scope}; aporta rutas, líneas y límites de lo comprobado.`, {
  agentType:'explore', label:'Explorar alcance', effort:'low',
});
