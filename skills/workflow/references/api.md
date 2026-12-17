# codex-wf script API

Export a literal `meta` with `name` and `description`. Optional fields include
`phases: [{title}]` and `sandbox: 'read-only' | 'workspace-write'`. The default
is read-only. Top-level `return` publishes JSON. A `.ts` source is parsed as
TypeScript. A literal `meta.argsSchema` validates the supplied JSON `args`
before launch, for example `{type: 'object', required: ['paths']}`.
`meta.cacheByRepoState: true` binds read-only reuse to Git HEAD and working-tree changes.
Scripts have no imports, direct file access, network, processes, timers or wall clock.

## Agents and composition

- `await agent(prompt, opts?)` returns text, schema-validated JSON, or `null`
  on failure or stop. Options include `label`, `phase`, `schema`, `model`,
  `effort`, `stallMs`, `timeoutMs`, `agentType` and `sandbox`. `timeoutMs`
  limits wall time from 1,000 to 86,400,000 ms. `stallMs` limits inactivity.
- `await agent.try('Review the diff', {timeoutMs: 60_000})` returns an object
  with `ok` and `agentId`. Success adds `value`, `tokens` and `reused`.
  Failure adds `reason` (such as `timeout` or `schema`) and `error`.
- `const s = await agent.session({label: 'Review'})` opens an app-server
  conversation. `await s.send('Review the diff')` returns the normal agent value.
  Send follow-up turns with `s.send`. Release with `await s.close()` in `finally`.
- Types resolve project, personal, then bundled. Model and effort use explicit options,
  the type, codex-wf defaults, then Codex defaults. Type and script cap permissions.
- In a writable Git workflow, `isolation: 'worktree'` returns `{result, worktree}`
  from `agent` and adds `worktree` to a successful `agent.try` report.
  `await worktree.diff(report.worktree, {maxBytes: 65_536})` reads that run's
  retained patch. Apply explicitly with `codex-wf apply <runId> <agentId>`.
- `await workflow('name', args?)` or `await workflow({scriptPath: 'child.ts'}, args?)`
  invokes a child up to four levels deep under `cwd`. Children share limits,
  cancel with the parent and reuse snapshots on resume.

## Repository reads

All reads are bounded, relative to `cwd` and recorded for deterministic resume.

| Example | Use |
|---|---|
| `await repo.glob('src/**/*.rs', {maxResults: 100})` | Match paths. |
| `await repo.listFiles({dir: 'src', maxResults: 100})` | List files beneath a directory. |
| `await repo.read('src/lib.rs', {startLine: 1, endLine: 30, maxBytes: 8192})` | Read a 1-based inclusive line range. Inspect `truncated`. A bounded read of a large file can return `totalLines: null`. |
| `await repo.gitStatus()` | Inspect Git status and the prefix from the Git root. |
| `await repo.gitDiff('HEAD~1..HEAD', {maxBytes: 65_536})` | Read a bounded diff. Set `target` to `null` for working-tree changes or pass `{statOnly: true}` for stats. |
| `await repo.gitLog({limit: 5, range: 'HEAD~5..HEAD'})` | Read bounded local commit history. |

## Scheduling control

- `await parallel(thunks, {concurrency: 2})` preserves input order and returns
  `null` for thrown branches. `await parallel.settled(thunks, {concurrency: 2})`
  returns `{ok: true, value}` or `{ok: false, error}` for each branch.
- `await pipeline(items, stage1, stage2, {concurrency: 2, onError})` runs each
  item's stages in order. A stage gets `(prev, item, index)`. A thrown stage
  stops that item with `null` unless `onError(error, item, stageIndex)` supplies
  a replacement. That stage index is zero-based.
- `await race([({agent}) => agent('Inspect A'), ({agent}) => agent('Inspect B')])`
  returns the first fulfilled branch and cancels outstanding work scoped to the
  race. Use each branch's passed-in `agent` and `workflow` after an `await`.
- `phase(title)` and `log(message)` record progress. Bound investigations by
  rounds and stop on missing evidence. `budget.total` and `budget.remaining()`
  are `null` without an explicit budget. `budget.spent()` returns known usage
  under the selected `budget_mode`. `budget.usage()` exposes uncached and
  cached input, output, reasoning and totals. `effective` excludes cached
  input and `gross` includes it. Active agents can overshoot the limit.

## Launch and resume

Call `workflow_capabilities` to negotiate contract version, operations, surfaces and progress.
`workflow_run` accepts `script`, `script_path` or `name`, an absolute `cwd`, actual JSON `args` and optional `wait_seconds` (0–50). `dry_run: true` validates without starting. `workflow_control` keeps pause/continue/stop and adds inspect_agent, stop_agent, restart_agent and steer_agent. Agent actions require an owned live run attempt plus stable `agent_id` and `generation` (starts at 1).
Inspect first: `inspect_agent` returns id, generation, state, phase, activity, `canSteer` and `reason`. `steer_agent` accepts 1..8192 UTF-8 bytes and returns status `accepted`, `unsupported`, `uncertain` or `rejected`; never resend `uncertain` automatically. Only `restart_agent` accepts validated `model_override`/`effort_override`. Approvals remain interactive for the owner and are never accepted through chat.
`workflow_wait` receives completion in the current turn. If only legacy tools exist, use `workflow_prepare` and `workflow_start` with the same preview and never launch twice. In a hosted session an idle completion notice can also be delivered.

With `resume_from`, `rerun_agents: ['agent-2']` invalidates the journal suffix
from the selection. `from_phase: 'Verification'` invalidates that phase onward.
`invalidate_repo: true` refreshes journaled reads, and `invalidate_on_git_change` enables Git-bound cache keys.
The global and project `config.toml` provide defaults. Use `doctor` to inspect them.

Pass `name` to select a built-in. Available names are `code-review` (review a
Git scope), `bug-hunt` (audit paths), `refactor-worktrees` (edit named groups
independently), `test-coverage` (create focused test patches) and
`deep-research` (answer a repository question with checked citations).

## Examples

```js
export const meta = {name: 'evidence-review', description: 'Review paths and verify evidence'};
const paths = await repo.glob('src/**/*.rs', {maxResults: 20});
return await pipeline(paths,
  (_, path) => agent(`Review ${path} and cite evidence.`),
  (report, path) => agent.try(`Verify the citations for ${path}: ${report}`),
  {concurrency: 2, onError: error => ({error: String(error)})});
```

```js
export const meta = {name: 'bounded-investigation', description: 'Investigate within a requested budget'};
const reports = [];
for (let round = 1; round <= 3 && budget.remaining() > 0; round++) {
  const report = await agent.try(`Investigate ${args.topic}, round ${round}. Prior evidence: ${JSON.stringify(reports)}`);
  if (!report.ok) break;
  reports.push(report.value);
}
return {reports, usage: budget.usage()};
```

```js
export const meta = {name: 'coverage-critic', description: 'Identify gaps against the requested criteria'};
const evidence = await parallel.settled(args.criteria.map(criterion =>
  () => agent(`Check ${criterion} and cite evidence.`)), {concurrency: 2});
return {evidence, verdict: await agent.try(`Identify gaps in ${JSON.stringify(evidence)}`)};
```
