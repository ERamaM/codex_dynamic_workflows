export const meta = {
  name: 'sub-workflow', description: 'Compone el workflow incluido code-review en solo lectura',
  sandbox: 'read-only', phases: [{title:'Revisión local'}],
};
phase('Revisión local');
return await workflow('code-review', {level:'low', ...(args?.target ? {target:args.target} : {})});
