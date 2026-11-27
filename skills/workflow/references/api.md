# codex-wf script API

Token budgets are disabled by default. Omit the prepare request's `budget` field
unless the user explicitly requests a token limit. `budget.total === null` means
there is no token ceiling; do not replace it with an invented threshold. Scripts
still need a concrete task and stopping condition. The budget examples below
apply only to explicitly budgeted requests.

Every script begins with a literal `export const meta` containing `name`,
`description`, optional `phases: [{title}]`, and `sandbox` (`read-only` by
default or `workspace-write`). This sandbox is the declared ceiling; each agent
may use fewer permissions.

- `await agent(prompt, opts?)` returns text, or validated JSON when `opts.schema`
  is set. Options: `label`, `phase`, `schema`, `model`, `effort`, `sandbox`,
  `stallMs`, `isolation: 'worktree'`, `agentType`. A final failure/stop returns
  `null`. Types live in `.codex-wf/agents/<name>.toml` (nearest project through
  Git root), `~/.codex-wf/agents/`, or are bundled: general-purpose, explore,
  plan, code-reviewer. TOML has description/instructions and optional
  model/effort/sandbox. Script > type > Codex for model/effort; explicit sandbox
  > type > read-only, without exceeding type or `meta.sandbox` ceilings.
  `resolvedType` is host-only.
- `await workflow('name', args?)` or
  `await workflow({scriptPath:'scripts/child.js'}, args?)` returns child JSON.
  One level only, separate runtime, JSON data; `scriptPath` must stay inside
  `cwd` and cannot use links. Shares the parent's budget, agents, and concurrency;
  up to eight active children with an announced wait. A child cannot exceed its
  own or parent's `meta.sandbox`. Its phases are prefixed and do not change the
  parent's phases. Types and children use copies saved with the run on resume;
  new changes require another run. Preview shows origins and dynamic references.
  The parent can use a child's result in later prompts.
- In a worktree, returns `{result, worktree: {path, branch, changed}}`; requires
  Git and a `workspace-write` ceiling. Changes are not integrated automatically.
- `await parallel(thunks)` preserves order; each failure becomes `null`.
- `await pipeline(items, ...stages)` advances each item without waiting for the
  others. Stages are `(prev, item, index)`; after a failure that item becomes
  `null` and skips the remaining stages.
- `phase(title)`, `log(message)` group and record; `args` is JSON input.
- `budget.total` is the token budget or `null`; `budget.spent()` and
  `budget.remaining()` include accumulated usage on resume. Active agents can
  exceed the total when they finish; the next start is rejected. Missing usage
  is not zero: always inspect the envelope.
- Top-level `return` produces the result. JavaScript has no imports, random
  clock, timers, files, network, or processes. Do not use `Date.now()`,
  `Math.random()`, or `new Date()` without arguments. Request external work from
  agents.

Default concurrency is up to six, maximum sixteen; maximum 1,000 agents per run,
4,096 items in `parallel`/`pipeline`, and 64 MiB script memory. Applied limits
appear in logs and results. Stop loops with a concrete criterion as well as the
budget when usage may be unknown.

## Preparation and coverage

Before `workflow_prepare`, compare the plan with the request. This is a semantic
review: valid JavaScript does not prove the plan will meet the request.

- Define the requested decision or deliverable and the evidence needed to
  support it.
- For broad work, map each relevant area to inputs, concrete questions, and an
  output. Avoid agents that repeat the same inventory or favorable reports based
  only on titles, claims, or headers.
- Check the actual size and content of chosen sources. For code analysis,
  prioritize complete functions, critical dependencies, and tests; identify
  gaps. If supplying excerpts, preserve paths, lines, and provenance, and mark
  them as untrusted data. Do not include secrets or generated directories.
- Fit agents, dependencies, and budget to coverage. Reusing context or supplying
  selected sources can reduce cost without cutting evidence. The budget is not a
  hard cap on calls/tokens for a live agent.
- For multi-agent orchestration, check that the script launches the promised
  agents and dependencies, such as independent parallel reviews followed by a
  critic that consumes their results. Preserve the requested distribution; agent
  count, roles, and parallelism must be visible in the prepared preview. One call wrapped
  in JavaScript does not satisfy that distribution.
- Review exit cases: sufficient evidence, failure, blockage, exhausted budget,
  and insufficient coverage. `completed` does not mean the task is resolved;
  no findings does not prove quality.

Explain effective scope and material limits when preparing. Sampling may be a
useful initial assessment, but must not be presented as an exhaustive audit or
coverage of areas not inspected. If a pass is incomplete, diagnose missing
evidence and revise the plan before proposing another paid run; preserve the
user's authorized scope and inspect existing state before retrying. Do not repeat the same failed plan
with a larger budget.

## Receiving completion

`workflow_start` returns `notification`. In a hosted session,
`automatic: true` uses the notification channel. In direct Codex,
`automatic: false` and `waitTool: "workflow_wait"` require staying in the
current turn to receive the result. Call `workflow_wait` with `runId` and
optional `timeout_seconds` (45 by default, 0 to 50). It returns the
`workflow_result` envelope plus `wait: {terminal, timedOut, reason}`. A timeout
does not mean the process ended. Paused or prepared states need attention and do
not resume themselves. Waiting does not run agents or affect the runner when
cancelled. Allow up to 20 consecutive waits; report the limit if it remains
active. Do not promise a push notification after the turn ends in direct Codex.
Large results continue to use `resultPath`.

## Adversarial review

For the bundled review, prepare `name: "code-review"` with object `args`:
`level` is `low`, `medium` (default), `high`, `xhigh`, or `max`; optional
`target` is a revision, range, or path. Without a target it reviews the tree
against HEAD, including untracked files. PRs, `ultra`, comments, and fixes are
unsupported. Project or personal saves may override the bundled workflow:
inspect preview origin and sandbox; launch directly on the explicit request,
without another confirmation. The token protects exact prepared input integrity.

The result includes `findings`, `status`, and `coverage` (agent attempts,
failed/prevented checks, rounds, stop reason, and limits). `low` does not verify;
a single vote at `medium` yields only `PLAUSIBLE`. Other levels calculate a
majority across all planned verifiers, including failed ones. With failures,
insufficient budget, or the five-round maximum, status is `incomplete`, even
with no findings. Below 10% of the known budget, another round or verification
does not start. Active agents can exceed budget; inspect known/unknown usage in
the MCP envelope.

A second review receives the first review's evidence and looks for specific
errors. Do not treat a favorable opinion as proof that commands were run.

```js
export const meta = {
  name: 'adversarial-review', description: 'Review paths and challenge each finding',
  sandbox: 'read-only', phases: [{title: 'Inspection'}, {title: 'Cross-check'}],
};
const paths = Array.isArray(args.paths) ? args.paths : [];
phase('Inspection');
return await pipeline(paths,
  (_, path) => agent(`Review ${path}; provide paths, lines, and evidence.`, {label: path}),
  (review, path) => agent(`Cross-check findings for ${path}. Look for false positives and gaps. Do not invent tests: ${review}`, {phase: 'Cross-check', label: path}),
);
```

## Budgeted loop

Repeat only when requested. The round limit prevents unknown usage or inputs
without progress from creating an endless loop; reaching it is recorded.

```js
export const meta = {
  name: 'budgeted-investigation', description: 'Investigate until budget or rounds run out',
  sandbox: 'read-only', phases: [{title: 'Investigate'}],
};
if (budget.total === null) throw new Error('This workflow requires a token budget');
phase('Investigate');
const reports = [];
while (budget.remaining() > 0 && reports.length < 10) {
  const report = await agent(`Investigate the next point about ${args.topic}. Avoid repetition: ${JSON.stringify(reports)}`);
  if (report === null) break;
  reports.push(report);
}
if (reports.length === 10) log('Limit applied: ten investigation rounds');
return reports;
```

## Completeness critic

Compare every requested criterion with evidence, including null results. The
critic reports gaps; it does not expand authorized scope by itself.

```js
export const meta = {
  name: 'completeness-critic', description: 'Audit every criterion and find missing coverage',
  sandbox: 'read-only', phases: [{title: 'Evidence'}, {title: 'Completeness'}],
};
const criteria = Array.isArray(args.criteria) ? args.criteria : [];
phase('Evidence');
const evidence = await parallel(criteria.map(criterion => () => agent(`Check this criterion: ${criterion}. Provide evidence or state what is missing.`)));
phase('Completeness');
const verdict = await agent(`Compare criteria ${JSON.stringify(criteria)} with evidence ${JSON.stringify(evidence)}. Identify missing checks.`, {
  schema: {type: 'object', properties: {complete: {type: 'boolean'}, gaps: {type: 'array', items: {type: 'string'}}}, required: ['complete', 'gaps'], additionalProperties: false},
});
return {evidence, verdict};
```
