export const meta = {
  name: 'sub-workflow', description: 'Compose the builtin code-review workflow in read-only mode',
  sandbox: 'read-only', phases: [{title:'Local review'}],
};
phase('Local review');
return await workflow('code-review', {level:'low', ...(args?.target ? {target:args.target} : {})});
