# codex-wf script API

Export literal `meta` with `name` and `description`; optional `phases: [{title}]`,
`sandbox: 'read-only' | 'workspace-write'` (default read-only), and literal `meta.argsSchema` validating JSON `args` before launch, e.g. `{type:'object',required:['paths']}`.
`meta.cacheByRepoState: true` binds read-only reuse to Git HEAD and working-tree changes.
A `.ts` source is parsed as TypeScript. Top-level `return` publishes JSON. Scripts have no imports, direct file access, network, processes, timers or wall clock.

## Agents and composition
- `await agent(prompt, opts?)` returns text, schema-validated JSON, or `null` on
  failure/stop. Options: `label`, `phase`, `schema`, `model`, `effort`, `stallMs`,
  `timeoutMs` (1,000..86,400,000 ms), `agentType`, `sandbox`.
- `await agent.try('Review the diff', {timeoutMs: 60_000})` returns `{ok, agentId}`;
  success adds `value`, `tokens`, `reused`; failure adds `reason` and `error`.
- `const s = await agent.session({label: 'Review'})`; `await s.send(prompt)` uses
  app-server follow-up turns; release in `finally` with `await s.close()`.
- Types resolve project, personal, then bundled. Model/effort: explicit, type, codex-wf
  defaults, Codex defaults. Type and script cap permissions.
- In a writable Git workflow, `isolation: 'worktree'` returns `{result, worktree}` from
  `agent` and adds `worktree` to successful `agent.try` reports. `worktree.diff` (e.g.
  `await worktree.diff(report.worktree, {maxBytes: 65_536})`) reads the retained patch;
  apply explicitly with `codex-wf apply <runId> <agentId>`.
- `await workflow('name', args?)` or `await workflow({scriptPath:'child.ts'}, args?)` runs
  a child up to four levels under `cwd`; children share limits, cancel with the parent
  and reuse snapshots on resume.

## Repository reads
All reads are bounded, relative to `cwd` and recorded for deterministic resume.

| Example | Use |
|---|---|
| `await repo.glob('src/**/*.rs', {maxResults: 100})` | Match paths. |
| `await repo.listFiles({dir: 'src', maxResults: 100})` | List files beneath a directory. |
| `await repo.read('src/lib.rs', {startLine: 1, endLine: 30, maxBytes: 8192})` | 1-based inclusive range; inspect `truncated` and nullable `totalLines`. |
| `await repo.gitStatus()` | Inspect Git status and the prefix from the Git root. |
| `await repo.gitDiff('HEAD~1..HEAD', {maxBytes: 65_536})` | Bounded diff; `target: null` reads working-tree changes; `{statOnly: true}` reads stats. |
| `await repo.gitLog({limit: 5, range: 'HEAD~5..HEAD'})` | Bounded local commit history. |

## Scheduling control
- `await parallel(thunks, {concurrency: 2})` preserves input order and returns `null` for
  thrown branches. `await parallel.settled(thunks, {concurrency: 2})` returns
  `{ok: true, value}` or `{ok: false, error}` for each branch.
- `await pipeline(items, stage1, stage2, {concurrency: 2, onError})` runs each item's stages in order; a stage gets `(prev, item, index)`. A thrown stage stops that item with `null` unless `onError(error, item, stageIndex)` supplies a replacement; stage indexes are zero-based. `await race([({agent}) => agent('A'), ({agent}) => agent('B')])` returns the first fulfilled branch and cancels outstanding scoped work.
- `phase(title)` and `log(message)` record progress. Bound investigations by rounds and
  stop on missing evidence. `budget.total` and `budget.remaining()` are `null` without an
  explicit budget. `budget.spent()` uses `budget_mode`; `budget.usage()` exposes
  uncached/cached input, output, reasoning and totals; `effective` excludes cached input
  and `gross` includes it. Active agents can overshoot.

## Team planning (`ultracode`)
- `await team.create({members, tasks, plan?, input?})`: M17 members/tasks plus optional
  `plan` and `input`, provided together; the host computes the SHA-256 `inputHash`.
  `await team.resumePlan(args)` returns `null` or the recovered team facade for the same
  args, rejecting a mismatched hash.
- `await t.board()` returns the M17 board plus `planHistory`
  `[{revision, inputHash, plan, reason, added, removed, changed}]` (full plans for
  private host JS; public M15 summaries sanitize them). `await t.revise(plan, reason)`
  replans pending tasks only with a FULL task list; non-pending tasks are immutable. At
  most 3 revisions follow the initial plan; two rounds without new evidence stop early,
  and sandbox, scope or goal increases are rejected.
- `t.work(...)` returns `{result, evidence, fence}`; `result` is a JSON string
  `{inspected, findings:[{file, startLine, endLine, fingerprint, scenario, evidence}],
  testsPassed, sampled}`. `t.review(...)` returns `{approved, reason}`. Writes use M17
  isolation and are never applied automatically.
- `ultracode` is a registered built-in workflow (not a script rewrite): args are exactly `{goal, scope, constraints, acceptance, mode, distribution?, model?}`; `mode` is `review` or `implement`, `scope` and `acceptance` are nonempty repository-relative paths/criteria, `distribution` is `{workers 1..16, parallelism 1..16 <= workers}`, review narrows `workspace-write` to read-only, and no budget is set by default.

## Launch and resume
Call `workflow_capabilities` to negotiate contract version, operations, surfaces and
progress. `workflow_run` accepts `script`, `script_path` or `name` (built-ins: `code-review`, `ultracode`, `bug-hunt`, `refactor-worktrees`, `test-coverage`, `deep-research`), absolute `cwd`, actual JSON `args` and optional `wait_seconds` (0–50). `dry_run: true` validates without starting.
`workflow_control` keeps pause/continue/stop and adds inspect_agent, stop_agent, restart_agent and steer_agent. Agent actions require an owned live run attempt plus stable `agent_id` and `generation` (starts at 1). Inspect first: `inspect_agent` returns id, generation, state, phase, activity, `canSteer` and `reason`. `steer_agent` accepts 1..8192 UTF-8 bytes and returns status `accepted`, `unsupported`, `uncertain` or `rejected`; never resend `uncertain` automatically. Only `restart_agent` accepts validated `model_override`/`effort_override`. Approvals remain interactive for the owner and are never accepted through chat.
If only legacy tools exist, use `workflow_prepare` and `workflow_start` with the same preview and never launch twice. `workflow_wait` receives completion in the current turn; hosted sessions can also receive an idle completion notice. Use `workflow_save` for named custom scripts only. Export sanitized arguments only on explicit request via `codex-wf ultracode-template [--implement] [--output FILE]`.
Discover workflows with `workflow_search` or `catalog_search` (query, tag, origin, sandbox, cwd) before choosing one: results include safe descriptions, args examples, permissions and collisions. Name resolution keeps project (closest), personal, builtin precedence; `project:name`, `personal:name`, `builtin:name` and catalog `namespace/name` pin one origin, and `ultracode` stays reserved to builtin. Listing never downloads or starts agents.
With `resume_from`, `rerun_agents: ['agent-2']` invalidates the journal suffix from the selection; `from_phase: 'Verification'` invalidates that phase onward; `invalidate_repo: true` refreshes journaled reads; `invalidate_on_git_change` binds cache keys to Git. Global and project `config.toml` provide defaults; use `doctor` to inspect them.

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
